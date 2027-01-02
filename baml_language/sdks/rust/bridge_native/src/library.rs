//! Loading a library built by `baml build --shared` and calling it.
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
//!
//! The table of calls in flight and the event thread belong to the loaded
//! library image owned by this SDK: if another embedded SDK in the same
//! process has already initialized the same library file (`ALREADY`), loading
//! fails loudly instead of starting a second reader thread on the same queue.
//! When the event thread has to stop (the library shut down, a return code it
//! does not know, a poll error, a panic), every call in flight fails with the
//! reason and new async calls fail at once instead of waiting forever. A waker
//! that panics cannot stop it. The library is never unloaded.
//!
//! Async calls need a Unix platform for now (the event thread waits with
//! `poll`); elsewhere they return an error and the `_sync` functions work.

#![allow(unsafe_code)]

#[cfg(unix)]
use std::ffi::c_int;
use std::{
    cell::RefCell,
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, OnceLock, RwLock},
    task::{Context, Poll, Waker},
};

use serde_json::Value as Json;

use super::{
    check,
    error::{ArgumentError, DecodeError, Error, SdkError, ThrownValue},
    function::{Handle, ReleaseFn},
    host::{CANCELLED_CLASS, CANCELLED_MESSAGE, Window},
    realized_ty::{RealizedTy, WireHead, decode_realized_ty},
    sysops::{InitConfig, SysopCompleteFn, SysopRuntime},
    value::{DescribedTy, Value, decode_dynamic},
    wire::{EncodeBuf, Reader, Writer},
};

// Return codes and statuses of `baml_lib.h`.
const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
#[cfg_attr(not(unix), allow(dead_code))]
const EMPTY: i32 = 2;
const ALREADY: i32 = 3;
const UNKNOWN_HANDLE: i32 = 5;
const HOST_CALL: i32 = 6;
const UNKNOWN_REPLY: i32 = 7;
const WRONG_REPLY: i32 = 8;
const NOT_INSTANTIABLE: i32 = 9;
const ERR_NOT_INITIALIZED: i32 = -1;
const ERR_INVALID_ARG: i32 = -2;
const ERR_TYPE_MISMATCH: i32 = -5;
const ERR_INDEX_OUT_OF_BOUNDS: i32 = -6;
const ERR_KEY_NOT_FOUND: i32 = -7;
const ERR_INVALID_OPERATION: i32 = -9;
const ERR_FIELD_NOT_FOUND: i32 = -10;

const RETURNED: u32 = 0;
const THREW: u32 = 1;
const PANICKED: u32 = 2;
const EXITED: u32 = 3;
const CANCELLED: u32 = 4;
const TIMED_OUT: u32 = 5;
const REFUSED: u32 = 6;

const TARGET_EXPORT: u32 = 0;
pub(crate) const TARGET_CALLABLE: u32 = 1;
/// OR-ed into a target kind: the arguments start with an options block.
const TARGET_OPTIONS: u32 = 0x100;
/// Option bit 0: cancel tokens.
const OPTION_CANCEL: u32 = 1;
#[cfg_attr(not(unix), allow(dead_code))]
const EVENT_FINISHED: u32 = 1;
const EVENT_HOST_CALL: u32 = 2;
#[cfg_attr(not(unix), allow(dead_code))]
const EVENT_HOST_FN_DROPPED: u32 = 3;
#[cfg_attr(not(unix), allow(dead_code))]
const EVENT_HOST_VALUE_DROPPED: u32 = 5;
#[cfg_attr(not(unix), allow(dead_code))]
const EVENT_SYSOP: u32 = 6;

/// The flat handles-only wire format version (Format v7).
const FORMAT: u64 = 7;

#[repr(C)]
struct Config {
    size: u32,
    workers: u32,
    max_calls: u32,
    sysop_flags: u32,
    sysop_policy_mask: u64,
    env_overrides: *const u8,
    env_overrides_len: usize,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct CallResult {
    call: u64,
    status: u32,
    kind: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct Event {
    call: u64,
    kind: u32,
    status: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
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
type HostReplyFn = unsafe extern "C" fn(u64, u32, *const u8, usize) -> i32;
type InstantiateFn =
    unsafe extern "C" fn(u64, *const u8, usize, *mut u64, *mut u8, usize, *mut usize) -> i32;
type ReplySyncFn =
    unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut CallResult) -> i32;
type InterfaceDigestFn = unsafe extern "C" fn(*mut u8, usize) -> usize;

// Bridge3 flat handle operation C ABI function types (Format v7).
type LastErrorFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
type AllocFn = unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32;
type AllocTypedFn = unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32;
type FieldGetFn = unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32;
type FieldSetFn = unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32;
type ContainerLenFn = unsafe extern "C" fn(u64, *mut u64) -> i32;
type ListGetFn = unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32;
type ListSetFn = unsafe extern "C" fn(u64, u64, *const u8, usize) -> i32;
type ListPushFn = unsafe extern "C" fn(u64, *const u8, usize) -> i32;
type ListPopFn = unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32;
type ListSliceFn = unsafe extern "C" fn(u64, u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32;
type ContainerClearFn = unsafe extern "C" fn(u64) -> i32;
type MapHasFn = unsafe extern "C" fn(u64, *const u8, usize, *mut u8) -> i32;
type MapGetFn = unsafe extern "C" fn(
    u64,
    *const u8,
    usize,
    *mut u8,
    *mut u8,
    usize,
    *mut usize,
    *mut u64,
) -> i32;
type MapSetFn = unsafe extern "C" fn(u64, *const u8, usize, *const u8, usize) -> i32;
type HandleRetainFn = unsafe extern "C" fn(u64) -> i32;
type HandleKindFn = unsafe extern "C" fn(u64, *mut u8) -> i32;
type HandleTypeIdFn = unsafe extern "C" fn(u64, *mut u32) -> i32;
type HandleTypeFn = unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32;
type RealizedTypeFn = unsafe extern "C" fn(u32, *mut u8, usize, *mut usize, *mut u64) -> i32;
type HandleIsTypeFn = unsafe extern "C" fn(u64, *const u8, usize, *mut u8) -> i32;
type HandleSameFn = unsafe extern "C" fn(u64, u64, *mut u8) -> i32;
type HandleDowngradeFn = unsafe extern "C" fn(u64, *mut u64) -> i32;
type HandleUpgradeFn = unsafe extern "C" fn(u64, *mut u64) -> i32;
pub(crate) type HandleWeakReleaseFn = unsafe extern "C" fn(u64) -> i32;
type FutureAwaitFn = unsafe extern "C" fn(u64, u32, u64, *mut u64) -> i32;
type FutureCancelFn = unsafe extern "C" fn(u64, *mut u8) -> i32;

/// Runtime ABI metadata reported by `abi_info()` on a generated SDK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbiInfo {
    /// Wire/describe format version (6 for Bridge3 v1).
    pub format: u64,
    /// Capabilities advertised by the loaded native library.
    pub capabilities: Vec<String>,
    /// Hex-encoded 32-byte SHA-256 interface digest from `baml_lib_interface_digest`.
    pub interface_digest: String,
    /// Whether the loaded library advertises the Bridge3 `"handles"` capability.
    pub handles: bool,
}

/// What a generated SDK knows about its program, as static tables.
#[doc(hidden)]
pub struct Program {
    /// Every function the SDK calls, by the index generated code uses.
    pub functions: &'static [FunctionDecl],
    /// The classes and enums generated code writes self-describing (tags 10
    /// and 11) or reads back from a thrown value, by number.
    pub types: &'static [TypeDecl],
}

/// One class or enum the SDK knows.
#[doc(hidden)]
pub struct TypeDecl {
    /// Qualified name, as `baml_lib_describe` reports it.
    pub name: &'static str,
    /// The type's own shape: a class's fields with their names and types
    /// (other classes and enums by name), an enum's variants in order. It is
    /// compared with the library's at load time: a type whose shape differs
    /// is never decoded or sent, because its straight-line codec would read
    /// the bytes wrongly.
    pub shape: &'static str,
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
    /// A function of the program's own package. One of another package
    /// (`baml.spawn.CancelToken.new`) is callable when the library exports
    /// it, and "not available natively" otherwise, which is not a link
    /// error.
    pub local: bool,
}

/// A function of the SDK linked to the library.
pub(crate) struct FunctionLink {
    id: u64,
    /// The result's type, to read a result nobody takes (its handles).
    returns: Arc<DescribedTy>,
    /// The declared throws type: a thrown value names its member there.
    throws: Option<Arc<DescribedTy>>,
}

/// A class or enum of the loaded library.
pub(crate) struct TypeDef {
    pub(crate) qualified: String,
    pub(crate) type_params: usize,
    pub(crate) kind: TypeKind,
}

pub(crate) enum TypeKind {
    Class(Vec<(String, DescribedTy)>),
    Enum(Vec<String>),
    Interface(Vec<(String, DescribedTy)>),
    /// Crosses as a handle (a file, a class with a private field).
    Opaque,
    Other,
}

/// Cached `baml_lib_handle_is_type` results keyed by `(realized_type_id, type_desc_json)`,
/// scoped to the active runtime generation.
type IsTypeCache = (Option<u64>, HashMap<(u32, String), bool>);

/// Derived functions by (SDK function number, the type arguments' Rust
/// types): the library generation each was made in, and its link.
type DerivedCache = HashMap<(usize, Vec<std::any::TypeId>), (Option<u64>, Arc<FunctionLink>)>;

/// Cached canonical [`RealizedTy`] values scoped to a library generation.
type RealizedTypeCache = (Option<u64>, HashMap<u32, Arc<RealizedTy>>);

/// The SDK's tables linked to one library's ids.
#[doc(hidden)]
pub struct Linked {
    /// The loaded image (`None` only in unit tests).
    shared: Option<&'static Shared>,
    program: &'static Program,
    functions: Vec<Result<FunctionLink, String>>,
    /// Per function: of another package and not exported by the library
    /// (expected: left out of [`Linked::link_errors`]).
    unexported: Vec<bool>,
    /// The SDK type number of every library type listed under an SDK
    /// type's name, whatever its shape.
    sdk_index_of_lib: HashMap<u32, usize>,
    type_ids: Vec<Option<u32>>,
    /// Why a type the library lists under the SDK's name cannot be used
    /// (its shape differs), by SDK type number.
    type_errors: Vec<Option<String>>,
    /// `true` iff any entry in `type_errors` is `Some` (fast-path guard).
    has_type_errors: bool,
    sdk_types: HashMap<u32, usize>,
    described: Vec<TypeDef>,
    by_name: HashMap<String, u32>,
    /// Derived functions of generic ones, by (SDK function number, the
    /// type arguments' Rust types), with the library generation they were
    /// made in: a derived id does not survive a restart.
    derived: Mutex<DerivedCache>,
    /// Static nominal fallback entries used only when the library lacks
    /// `baml_lib_realized_type` (or in unit tests without a loaded library).
    nominal_realized_types: HashMap<u32, Arc<RealizedTy>>,
    /// Session cache of canonical [`RealizedTy`] values keyed by
    /// `realized_type_id` (fetched once via `baml_lib_realized_type` or
    /// `baml_lib_handle_type`), scoped to the library's active runtime
    /// generation so dynamic `rtid`s reassigned after a restart never hit
    /// stale entries.
    realized_types: RwLock<RealizedTypeCache>,
    /// Session cache of `baml_lib_handle_is_type` results keyed by `(rtid, type_desc)`.
    is_type_cache: RwLock<IsTypeCache>,
    /// Test-only synthetic runtime generation when `shared` is `None`.
    #[cfg(test)]
    test_generation: Mutex<Option<u64>>,
    /// Test-only hooks for `field_get` and handle `release` when `shared` is `None`.
    #[cfg(test)]
    test_field_get: Mutex<Option<FieldGetFn>>,
    #[cfg(test)]
    test_release: Mutex<Option<ReleaseFn>>,
    /// `describe` lists the `call_options` capability (cancel tokens).
    pub(crate) call_options: bool,
    /// Library function id of `baml.spawn.CancelToken.is_cancelled`, if exported.
    cancel_token_is_cancelled: Option<u32>,
    /// Runtime ABI metadata captured at load time for `abi_info()`.
    abi_info: AbiInfo,
}

impl Linked {
    pub(crate) fn new(
        program: &'static Program,
        describe: &Json,
        shared: Option<&'static Shared>,
    ) -> Self {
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
                Some("opaque") => TypeKind::Opaque,
                Some("enum") => TypeKind::Enum(
                    t["variants"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                        .iter()
                        .map(|v| v.as_str().unwrap_or("").to_string())
                        .collect(),
                ),
                Some("interface") => TypeKind::Interface(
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
                _ => TypeKind::Other,
            };
            let id = u32::try_from(t["id"].as_u64().unwrap_or(index as u64)).unwrap_or(u32::MAX);
            let type_params = usize::try_from(t["type_params"].as_u64().unwrap_or(0)).unwrap_or(0);
            by_name.insert(qualified.clone(), id);
            if let Some(name) = t["name"].as_str() {
                by_name.entry(name.to_string()).or_insert(id);
            }
            described.push(TypeDef {
                qualified,
                type_params,
                kind,
            });
        }

        let type_ids: Vec<Option<u32>> = program
            .types
            .iter()
            .map(|decl| by_name.get(decl.name).copied())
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
        let cancel_token_is_cancelled = library_functions
            .get("baml.spawn.CancelToken.is_cancelled")
            .and_then(|f| f["id"].as_u64())
            .and_then(|id| u32::try_from(id).ok());
        let capabilities: Vec<String> = describe["capabilities"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let format = describe["format"].as_u64().unwrap_or(FORMAT);
        let handles = capabilities.iter().any(|c| c == "handles");
        let interface_digest = shared.map(Shared::interface_digest_hex).unwrap_or_default();
        let call_options = capabilities.iter().any(|c| c == "call_options");
        let abi_info = AbiInfo {
            format,
            capabilities,
            interface_digest,
            handles,
        };
        let mut initial_realized_types = HashMap::new();
        let has_realized_type_abi = shared.is_some_and(|s| s.api.realized_type.is_some());
        if !has_realized_type_abi {
            for (index, t) in describe["types"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .enumerate()
            {
                let id =
                    u32::try_from(t["id"].as_u64().unwrap_or(index as u64)).unwrap_or(u32::MAX);
                let type_params = t["type_params"].as_u64().unwrap_or(0);
                if type_params > 0 {
                    continue;
                }
                if let Some(def) = described.get(index) {
                    let head = WireHead::new(0, Some(id), def.qualified.clone());
                    let ty = match def.kind {
                        TypeKind::Class(_) | TypeKind::Opaque => {
                            Some(RealizedTy::Class(head, Box::new([])))
                        }
                        TypeKind::Enum(_) => Some(RealizedTy::Enum(head)),
                        TypeKind::Interface(_) => {
                            Some(RealizedTy::Interface(head, Box::new([]), Box::new([])))
                        }
                        TypeKind::Other => None,
                    };
                    if let Some(ty) = ty {
                        initial_realized_types.insert(id, Arc::new(ty));
                    }
                }
            }
        }
        let initial_generation = shared.and_then(Shared::generation);
        let mut linked = Self {
            shared,
            program,
            functions: Vec::new(),
            unexported: Vec::new(),
            type_errors: vec![None; type_ids.len()],
            has_type_errors: false,
            sdk_index_of_lib: HashMap::new(),
            type_ids,
            sdk_types,
            described,
            by_name,
            derived: Mutex::new(HashMap::new()),
            realized_types: RwLock::new((initial_generation, initial_realized_types.clone())),
            is_type_cache: RwLock::new((initial_generation, HashMap::new())),
            nominal_realized_types: initial_realized_types,
            #[cfg(test)]
            test_generation: Mutex::new(None),
            #[cfg(test)]
            test_field_get: Mutex::new(None),
            #[cfg(test)]
            test_release: Mutex::new(None),
            call_options,
            cancel_token_is_cancelled,
            abi_info,
        };
        // Every SDK type the library lists under its name, whatever its shape.
        linked.sdk_index_of_lib = linked
            .type_ids
            .iter()
            .enumerate()
            .filter_map(|(index, id)| id.map(|id| (id, index)))
            .collect();
        linked.type_errors = program
            .types
            .iter()
            .zip(&linked.type_ids)
            .map(|(decl, id)| {
                let id = (*id)?;
                (!linked.same_type(id, decl.shape)).then(|| {
                    format!(
                        "the library's `{}` differs from the one this SDK was generated for \
                         (SDK: {}, library: {}); regenerate the SDK and repack the library \
                         from the same sources",
                        decl.name,
                        decl.shape,
                        shape::of_type(id, &linked)
                    )
                })
            })
            .collect();
        // A class is unusable when anything its fields reach is: a value of
        // it (thrown, sent, or read back) would hold the changed type. The
        // walk is transitive, so one pass over the own errors is the fixed
        // point.
        linked.type_errors = (0..linked.type_errors.len())
            .map(|index| {
                if let Some(own) = &linked.type_errors[index] {
                    return Some(own.clone());
                }
                let id = linked.type_ids[index]?;
                let mut reached = Vec::new();
                if let Some(TypeKind::Class(fields)) = linked.described(id).map(|d| &d.kind) {
                    for (_, t) in fields {
                        check::mentions(t, &mut reached);
                    }
                }
                linked.reached_type_error(reached).map(|reason| {
                    format!(
                        "`{}` holds a type this SDK reads differently: {reason}",
                        program.types[index].name
                    )
                })
            })
            .collect();
        linked.has_type_errors = linked.type_errors.iter().any(Option::is_some);
        // A method is listed as `<class name>.<method>` with the class's
        // short name, which two namespaces can share: it is found by its
        // class's id (`method_of`) and its own name.
        let method = |decl_name: &str| -> Option<&Json> {
            let (class, method) = decl_name.rsplit_once('.')?;
            let class_id = u64::from(*linked.by_name.get(class)?);
            describe["functions"].as_array()?.iter().find(|f| {
                // An interface implementation's method (`<Dog as
                // Animal>.speak`, it has an `interface`) or a virtual interface
                // method (`<dyn Animal>.speak`, it has `virtual_interface`) is
                // found by its whole name only, never as the class's own method.
                f["method_of"].as_u64() == Some(class_id)
                    && f.get("interface").is_none_or(Json::is_null)
                    && f.get("virtual_interface").is_none_or(Json::is_null)
                    && f["name"]
                        .as_str()
                        .and_then(|n| n.rsplit_once('.'))
                        .is_some_and(|(_, m)| m == method)
            })
        };
        linked.unexported = program
            .functions
            .iter()
            .map(|decl| {
                !decl.local
                    && method(decl.name)
                        .or_else(|| library_functions.get(decl.name).copied())
                        .is_none()
            })
            .collect();
        linked.functions = program
            .functions
            .iter()
            .map(|decl| {
                let Some(f) = method(decl.name).or_else(|| library_functions.get(decl.name).copied())
                else {
                    if !decl.local {
                        return Err(format!(
                            "`{}` is not available natively: the library does not export it (a \
                             function of another package is exported only when the library is \
                             packed with that package)",
                            decl.name
                        ));
                    }
                    return Err(format!(
                        "the library has no function `{}` (it was built from another version of the program)",
                        decl.name
                    ));
                };
                let mismatch = || {
                    format!(
                        "the library's `{}` has another signature than this SDK expects \
                         (SDK: {}, library: {}); regenerate the SDK and repack the library \
                         from the same sources",
                        decl.name,
                        decl.shape,
                        shape::of_function(f, &linked)
                    )
                };
                let sdk = check::parse_function(decl.shape).ok_or_else(mismatch)?;
                let params = f["params"].as_array().map(Vec::as_slice).unwrap_or_default();
                if params.len() != sdk.params.len() {
                    return Err(mismatch());
                }
                let mut mentioned = Vec::new();
                for (p, (name, has_default, ty)) in params.iter().zip(&sdk.params) {
                    let lib = DescribedTy::parse(&p["type"]);
                    if p["name"].as_str() != Some(name.as_str())
                        || p["has_default"].as_bool().unwrap_or(false) != *has_default
                        || !check::same(&lib, ty, &linked)
                    {
                        return Err(mismatch());
                    }
                    check::mentions(&lib, &mut mentioned);
                }
                let returns = DescribedTy::parse(&f["returns"]);
                if !check::same(&returns, &sdk.returns, &linked) {
                    return Err(mismatch());
                }
                check::mentions(&returns, &mut mentioned);
                // A function that reaches a type the SDK reads differently is
                // never called.
                if let Some(reason) = linked.reached_type_error(mentioned) {
                    return Err(format!("`{}` cannot be called: {reason}", decl.name));
                }
                let id = f["id"]
                    .as_u64()
                    .ok_or_else(|| format!("`{}` has no id", decl.name))?;
                let throws = (!f["throws"].is_null()).then(|| Arc::new(DescribedTy::parse(&f["throws"])));
                Ok(FunctionLink {
                    id,
                    returns: Arc::new(returns),
                    throws,
                })
            })
            .collect();
        linked
    }

    /// Whether the library's class or enum `id` is the SDK's `shape`.
    fn same_type(&self, id: u32, shape: &str) -> bool {
        let Some(def) = self.described(id) else {
            return false;
        };
        match (&def.kind, check::parse_type(shape)) {
            (TypeKind::Class(fields), Some(check::TypeShape::Class(sdk))) => {
                fields.len() == sdk.len()
                    && fields
                        .iter()
                        .zip(&sdk)
                        .all(|((name, lib), (sdk_name, sdk_ty))| {
                            name == sdk_name && check::same(lib, sdk_ty, self)
                        })
            }
            (TypeKind::Enum(variants), Some(check::TypeShape::Enum(sdk))) => *variants == sdk,
            (TypeKind::Interface(fields), Some(check::TypeShape::Interface(sdk))) => {
                fields.len() == sdk.len()
                    && fields
                        .iter()
                        .zip(&sdk)
                        .all(|((name, lib), (sdk_name, sdk_ty))| {
                            name == sdk_name && check::same(lib, sdk_ty, self)
                        })
            }
            (TypeKind::Opaque, Some(check::TypeShape::Opaque)) => true,
            _ => false,
        }
    }

    /// The first type error among the library types `ids` mention, through
    /// class fields.
    pub(crate) fn reached_type_error(&self, mut ids: Vec<u32>) -> Option<String> {
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = ids.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(index) = self.sdk_index_of_lib.get(&id)
                && let Some(reason) = self.type_error(*index)
            {
                return Some(reason.to_string());
            }
            if let Some(TypeKind::Class(fields)) = self.described(id).map(|d| &d.kind) {
                for (_, t) in fields {
                    check::mentions(t, &mut ids);
                }
            }
        }
        None
    }

    /// Whether the library type `id` is the SDK's type number `index`: an
    /// error when it is, but its shape differs (never a value of it).
    pub(crate) fn is_type(&self, id: u32, index: usize) -> Result<bool, DecodeError> {
        if self.sdk_index_of_lib.get(&id) != Some(&index) {
            return Ok(false);
        }
        match self.type_error(index) {
            None => Ok(true),
            Some(reason) => Err(DecodeError::TypeMismatch {
                reason: reason.to_string(),
            }),
        }
    }

    /// Every function and type of the SDK that cannot be used with this
    /// library, with the reason.
    pub(crate) fn link_errors(&self) -> Vec<String> {
        self.functions
            .iter()
            .zip(&self.unexported)
            .filter(|(_, unexported)| !**unexported)
            .filter_map(|(f, _)| f.as_ref().err().cloned())
            .chain(self.type_errors().map(str::to_string))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn link_errors_for_tests(&self) -> Vec<String> {
        self.link_errors()
    }

    #[inline]
    #[doc(hidden)]
    pub fn type_id(&self, index: usize) -> Option<u32> {
        self.type_ids.get(index).copied().flatten()
    }

    fn current_runtime_generation(&self) -> Option<u64> {
        if let Some(shared) = self.shared {
            shared.generation()
        } else {
            #[cfg(test)]
            {
                *lock(&self.test_generation)
            }
            #[cfg(not(test))]
            {
                None
            }
        }
    }

    fn get_cached_realized_type(
        &self,
        rtid: u32,
        current_gen: Option<u64>,
    ) -> Option<Arc<RealizedTy>> {
        let guard = self
            .realized_types
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.0 == current_gen {
            guard.1.get(&rtid).map(Arc::clone)
        } else {
            None
        }
    }

    fn insert_cached_realized_type(
        &self,
        rtid: u32,
        ty: &Arc<RealizedTy>,
        current_gen: Option<u64>,
    ) {
        let mut guard = self
            .realized_types
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.0 != current_gen {
            guard.0 = current_gen;
            guard.1.clone_from(&self.nominal_realized_types);
        }
        guard.1.insert(rtid, Arc::clone(ty));
    }

    #[cfg(test)]
    pub(crate) fn set_test_generation_for_tests(&self, generation: Option<u64>) {
        *lock(&self.test_generation) = generation;
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn set_test_field_get_hooks_for_tests(
        &self,
        field_get: Option<FieldGetFn>,
        release: Option<ReleaseFn>,
    ) {
        *lock(&self.test_field_get) = field_get;
        *lock(&self.test_release) = release;
    }

    #[cfg(test)]
    pub(crate) fn cache_realized_type_for_tests(&self, rtid: u32, ty: RealizedTy) {
        let current_gen = self.current_runtime_generation();
        self.insert_cached_realized_type(rtid, &Arc::new(ty), current_gen);
    }

    /// Builds the expected [`WireHead`] for SDK type slot `index`, using the
    /// cached runtime `type_tag` if already populated.
    #[doc(hidden)]
    pub fn wire_head(&self, index: usize) -> WireHead {
        let describe_type_id = self.type_id(index);
        if let Some(id) = describe_type_id {
            let current_gen = self.current_runtime_generation();
            if let Some(cached) = self.get_cached_realized_type(id, current_gen) {
                match cached.as_ref() {
                    RealizedTy::Class(head, _)
                    | RealizedTy::Enum(head)
                    | RealizedTy::Interface(head, _, _)
                    | RealizedTy::TypeAlias(head) => return head.clone(),
                    _ => {}
                }
            }
        }
        WireHead::new(0, describe_type_id, self.type_name(index))
    }

    /// Builds the expected [`WireHead`] for a library type by qualified name.
    #[doc(hidden)]
    pub fn wire_head_by_name(&self, qualified: &str) -> WireHead {
        let describe_type_id = self.by_name.get(qualified).copied();
        if let Some(id) = describe_type_id {
            let current_gen = self.current_runtime_generation();
            if let Some(cached) = self.get_cached_realized_type(id, current_gen) {
                match cached.as_ref() {
                    RealizedTy::Class(head, _)
                    | RealizedTy::Enum(head)
                    | RealizedTy::Interface(head, _, _)
                    | RealizedTy::TypeAlias(head) => return head.clone(),
                    _ => {}
                }
            }
        }
        WireHead::new(0, describe_type_id, qualified)
    }

    /// Fails with [`DecodeError::TypeMismatch`] if the loaded library's
    /// definition of SDK type slot `index` differs from what this SDK was
    /// generated for.
    #[inline]
    #[doc(hidden)]
    pub fn check_sdk_type_ok(&self, index: usize) -> Result<(), DecodeError> {
        match self.type_error(index) {
            None => Ok(()),
            Some(reason) => Err(DecodeError::TypeMismatch {
                reason: reason.to_string(),
            }),
        }
    }

    /// Fails with [`DecodeError::TypeMismatch`] if `ty` mentions (directly or
    /// transitively through class fields) any type whose shape in the loaded
    /// library differs from what this SDK was generated for.
    #[inline]
    #[doc(hidden)]
    pub fn check_realized_ty_ok(&self, ty: &RealizedTy) -> Result<(), DecodeError> {
        fn collect(ty: &RealizedTy, out: &mut Vec<u32>) {
            match ty {
                RealizedTy::Class(head, args) => {
                    if let Some(id) = head.describe_type_id {
                        out.push(id);
                    }
                    for a in args {
                        collect(a, out);
                    }
                }
                RealizedTy::Interface(head, generics, assoc) => {
                    if let Some(id) = head.describe_type_id {
                        out.push(id);
                    }
                    for g in generics {
                        collect(g, out);
                    }
                    for (_, t) in assoc {
                        collect(t, out);
                    }
                }
                RealizedTy::Enum(head)
                | RealizedTy::EnumVariant(head, _)
                | RealizedTy::TypeAlias(head) => {
                    if let Some(id) = head.describe_type_id {
                        out.push(id);
                    }
                }
                RealizedTy::List(e) => collect(e, out),
                RealizedTy::Map { key, value } => {
                    collect(key, out);
                    collect(value, out);
                }
                RealizedTy::Union(ms) | RealizedTy::Tuple(ms) => {
                    for m in ms {
                        collect(m, out);
                    }
                }
                RealizedTy::Function {
                    params,
                    ret,
                    throws,
                } => {
                    for p in params {
                        collect(&p.ty, out);
                    }
                    collect(ret, out);
                    collect(throws, out);
                }
                RealizedTy::Future(v, t) => {
                    collect(v, out);
                    collect(t, out);
                }
                _ => {}
            }
        }
        if !self.has_type_errors {
            return Ok(());
        }
        let mut ids = Vec::new();
        collect(ty, &mut ids);
        match self.reached_type_error(ids) {
            None => Ok(()),
            Some(reason) => Err(DecodeError::TypeMismatch { reason }),
        }
    }

    fn run_staged_bytes(
        &self,
        handle_id: u64,
        call: impl FnOnce(*mut u8, usize, *mut usize, *mut u64) -> i32,
    ) -> Result<Vec<u8>, super::error::HandleError> {
        const SMALL_BUF: usize = 4096;
        let mut buf = [0u8; SMALL_BUF];
        let mut len = 0usize;
        let mut take_id = 0u64;
        let rc = call(buf.as_mut_ptr(), buf.len(), &raw mut len, &raw mut take_id);
        match rc {
            OK => Ok(buf[..len.min(buf.len())].to_vec()),
            TOO_SMALL => self.take_staged(take_id, len),
            other => Err(self.map_handle_error(other, handle_id)),
        }
    }

    fn fetch_realized_type_by_id(
        &self,
        rtid: u32,
        gen_before: Option<u64>,
    ) -> Result<Option<Arc<RealizedTy>>, super::error::HandleError> {
        let Some(shared) = self.shared else {
            return Ok(None);
        };
        let Some(rt_fn) = shared.api.realized_type else {
            return Ok(None);
        };
        let bytes = match self.run_staged_bytes(0, |out, cap, len, take_id| unsafe {
            rt_fn(rtid, out, cap, len, take_id)
        }) {
            Ok(b) => b,
            Err(super::error::HandleError::InvalidOperation { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let ty = decode_realized_ty(&bytes)
            .map_err(|msg| super::error::HandleError::InvalidOperation { message: msg })?
            .canonicalize();
        let arc = Arc::new(ty);
        let gen_after = self.current_runtime_generation();
        if gen_after == gen_before {
            self.insert_cached_realized_type(rtid, &arc, gen_after);
        }
        Ok(Some(arc))
    }

    /// Queries the exact canonical [`RealizedTy`] of a live handle via
    /// `baml_lib_handle_type`.
    pub fn handle_realized_type(
        &self,
        hid: u64,
    ) -> Result<Arc<RealizedTy>, super::error::HandleError> {
        let api = self.api()?;
        let Some(ht_fn) = api.handle_type else {
            return Err(super::error::HandleError::InvalidOperation {
                message: "loaded BAML library does not export `baml_lib_handle_type`".to_string(),
            });
        };
        let bytes = self.run_staged_bytes(hid, |out, cap, len, take_id| unsafe {
            ht_fn(hid, out, cap, len, take_id)
        })?;
        let ty = decode_realized_ty(&bytes)
            .map_err(|msg| super::error::HandleError::InvalidOperation { message: msg })?
            .canonicalize();
        Ok(Arc::new(ty))
    }

    /// Resolves the canonical [`RealizedTy`] for `(hid, rtid)` using the O(1)
    /// `realized_types` cache, lazily fetching via `baml_lib_realized_type(rtid)`
    /// and falling back to `baml_lib_handle_type(hid)` when needed.
    #[doc(hidden)]
    pub fn resolve_realized_type(
        &self,
        hid: u64,
        rtid: u32,
    ) -> Result<Arc<RealizedTy>, DecodeError> {
        let gen_before = self.current_runtime_generation();
        if rtid != u32::MAX
            && let Some(ty) = self.get_cached_realized_type(rtid, gen_before)
        {
            return Ok(ty);
        }
        if rtid != u32::MAX
            && let Some(ty) = self
                .fetch_realized_type_by_id(rtid, gen_before)
                .map_err(|e| DecodeError::TypeMismatch {
                    reason: format!("failed to fetch realized_type({rtid}): {e}"),
                })?
        {
            return Ok(ty);
        }
        let ty = self
            .handle_realized_type(hid)
            .map_err(|e| DecodeError::TypeMismatch {
                reason: format!("failed to fetch handle_type(hid={hid}, rtid={rtid}): {e}"),
            })?;
        if rtid != u32::MAX {
            let gen_after = self.current_runtime_generation();
            if gen_after == gen_before {
                self.insert_cached_realized_type(rtid, &ty, gen_after);
            }
        }
        Ok(ty)
    }

    pub(crate) fn type_name(&self, index: usize) -> &'static str {
        self.program.types.get(index).map_or("?", |decl| decl.name)
    }

    /// Why the SDK's type number `index` cannot be used with this library.
    #[inline]
    pub(crate) fn type_error(&self, index: usize) -> Option<&str> {
        self.type_errors.get(index).and_then(Option::as_deref)
    }

    /// Every type of the SDK whose shape differs in this library.
    pub(crate) fn type_errors(&self) -> impl Iterator<Item = &str> {
        self.type_errors.iter().filter_map(Option::as_deref)
    }

    #[inline]
    pub(crate) fn sdk_type(&self, id: u32) -> Option<usize> {
        self.sdk_types.get(&id).copied()
    }

    pub(crate) fn described(&self, id: u32) -> Option<&TypeDef> {
        self.described.get(id as usize)
    }

    /// The loaded image.
    pub(crate) fn shared(&self) -> Result<&'static Shared, SdkError> {
        self.shared
            .ok_or_else(|| SdkError::new("no BAML library is loaded for these tables"))
    }

    /// The function that releases this library's handles.
    pub(crate) fn release_fn(&self) -> Option<ReleaseFn> {
        #[cfg(test)]
        if let Some(release) = *lock(&self.test_release) {
            return Some(release);
        }
        self.shared.map(|s| s.api.release)
    }

    /// The `baml_lib_field_get` function pointer for reading class fields.
    pub(crate) fn field_get_fn(&self) -> Result<FieldGetFn, super::error::HandleError> {
        #[cfg(test)]
        if let Some(field_get) = *lock(&self.test_field_get) {
            return Ok(field_get);
        }
        Ok(self.api()?.field_get)
    }

    /// The function that releases this library's weak handles.
    pub(crate) fn weak_release_fn(&self) -> Option<HandleWeakReleaseFn> {
        self.shared.map(|s| s.api.handle_weak_release)
    }

    /// Runtime ABI metadata for this loaded library.
    pub(crate) fn abi_info(&self) -> &AbiInfo {
        &self.abi_info
    }

    /// Checks whether `handle` satisfies the BAML type described by `type_desc`
    /// (e.g. `{"kind":"interface","id":N,"args":[...]}`), caching the verdict by
    /// `(realized_type_id, type_desc)` scoped to the active runtime generation.
    pub fn handle_is_type(
        &self,
        handle: u64,
        rtid: Option<u32>,
        type_desc: &str,
    ) -> Result<bool, super::error::HandleError> {
        let generation = self.current_runtime_generation();
        if let Some(rtid) = rtid {
            let guard = self
                .is_type_cache
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.0 == generation
                && let Some(&cached) = guard.1.get(&(rtid, type_desc.to_string()))
            {
                return Ok(cached);
            }
        }
        let api = self.api()?;
        let Some(f) = api.handle_is_type else {
            return Err(super::error::HandleError::InvalidOperation {
                message: "loaded native library does not export baml_lib_handle_is_type"
                    .to_string(),
            });
        };
        let mut out = 0u8;
        let bytes = type_desc.as_bytes();
        // SAFETY: valid input buffer and out pointer.
        let rc = unsafe { f(handle, bytes.as_ptr(), bytes.len(), &raw mut out) };
        if rc != OK {
            return Err(self.map_handle_error(rc, handle));
        }
        let matches = out != 0;
        if let Some(rtid) = rtid {
            let mut guard = self
                .is_type_cache
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.0 != generation {
                guard.0 = generation;
                guard.1.clear();
            }
            guard.1.insert((rtid, type_desc.to_string()), matches);
        }
        Ok(matches)
    }

    /// Returns the loaded library's bound C ABI function table.
    pub(crate) fn api(&self) -> Result<&Api, super::error::HandleError> {
        self.shared
            .map(|s| &s.api)
            .ok_or_else(|| super::error::HandleError::RuntimeShutdown {
                message: "no BAML library is loaded".to_string(),
            })
    }

    /// Reads the calling thread's last handle-op error JSON/message from `baml_lib_last_error`.
    pub(crate) fn last_error_message(&self) -> String {
        let Some(shared) = self.shared else {
            return String::new();
        };
        let mut buf = [0u8; 512];
        // SAFETY: valid writable buffer.
        let n = unsafe { (shared.api.last_error)(buf.as_mut_ptr(), buf.len()) };
        if n == 0 {
            return String::new();
        }
        let raw = if n <= buf.len() {
            String::from_utf8_lossy(&buf[..n]).into_owned()
        } else {
            let mut big = vec![0u8; n];
            // SAFETY: valid writable buffer.
            let m = unsafe { (shared.api.last_error)(big.as_mut_ptr(), big.len()) };
            big.truncate(m.min(big.len()));
            String::from_utf8_lossy(&big).into_owned()
        };
        if let Ok(json) = serde_json::from_str::<Json>(&raw)
            && let Some(msg) = json["message"].as_str()
        {
            return msg.to_string();
        }
        raw
    }

    /// Maps a non-OK C ABI handle-op return code to a structured `HandleError`.
    pub(crate) fn map_handle_error(&self, rc: i32, handle_id: u64) -> super::error::HandleError {
        let message = self.last_error_message();
        match rc {
            UNKNOWN_HANDLE => super::error::HandleError::StaleHandle { handle_id, message },
            ERR_NOT_INITIALIZED => super::error::HandleError::RuntimeShutdown { message },
            ERR_TYPE_MISMATCH => super::error::HandleError::TypeMismatch { message },
            ERR_INDEX_OUT_OF_BOUNDS => super::error::HandleError::IndexOutOfBounds { message },
            ERR_KEY_NOT_FOUND => super::error::HandleError::KeyNotFound { message },
            ERR_INVALID_OPERATION | ERR_INVALID_ARG => {
                super::error::HandleError::InvalidOperation { message }
            }
            ERR_FIELD_NOT_FOUND => super::error::HandleError::FieldNotFound { message },
            code => super::error::HandleError::Unknown { code, message },
        }
    }

    /// Fetches variable-size staged bytes after a handle op returned `BAML_LIB_TOO_SMALL`
    /// with `take_id` (Option A1 atomic staging).
    pub(crate) fn take_staged(
        &self,
        take_id: u64,
        needed_len: usize,
    ) -> Result<Vec<u8>, super::error::HandleError> {
        let api = self.api()?;
        let mut out = vec![0u8; needed_len];
        let mut got = 0usize;
        // SAFETY: `out` holds `needed_len` writable bytes.
        let rc = unsafe { (api.take)(take_id, out.as_mut_ptr(), out.len(), &raw mut got) };
        if rc != OK {
            return Err(self.map_handle_error(rc, 0));
        }
        out.truncate(got.min(out.len()));
        Ok(out)
    }

    /// Starts the event reader thread when a handle op encoded host functions or
    /// host values (so their drop notices and callbacks are processed).
    pub(crate) fn ensure_reader_for_sent(
        &self,
        sent: &super::host::Sent,
    ) -> Result<(), super::error::HandleError> {
        let Some(shared) = self.shared else {
            return Ok(());
        };
        if !sent.host_fns.is_empty() {
            shared
                .start_reader()
                .map_err(|e| super::error::HandleError::InvalidOperation {
                    message: e.to_string(),
                })?;
        } else if !sent.tokens.is_empty() {
            let _ = shared.start_reader();
        }
        Ok(())
    }

    /// Which load of the library this is: handle ids are the library's
    /// own, so two handles name one object only within one load.
    pub(crate) fn load_id(&self) -> usize {
        self.shared.map_or(0, Shared::load_id)
    }

    /// Which loaded library image and active generation this table talks to.
    pub(crate) fn generation(&self) -> super::host::Generation {
        super::host::Generation {
            load: self.load_id(),
            generation: self.shared.and_then(Shared::observe_generation),
        }
    }

    pub(crate) fn described_by_name(&self, name: &str) -> Option<(u32, &TypeDef)> {
        let id = *self.by_name.get(name)?;
        Some((id, self.described.get(id as usize)?))
    }

    fn function(&self, index: usize) -> Result<&FunctionLink, SdkError> {
        match self.functions.get(index) {
            Some(Ok(link)) => Ok(link),
            Some(Err(why)) => Err(SdkError::new(why)),
            None => Err(SdkError::new(format!("no function number {index}"))),
        }
    }

    /// The derived function of generic function `index` for `type_args`:
    /// instantiated once per library generation and kept.
    fn derived<E>(
        &self,
        index: usize,
        type_args: &[super::TypeArg],
    ) -> Result<Arc<FunctionLink>, Error<E>> {
        let generic = self.function(index)?;
        let shared = self.shared()?;
        let generation = shared.generation();
        let key = (index, type_args.iter().map(|t| t.id).collect::<Vec<_>>());
        if let Some((made_in, link)) = lock(&self.derived).get(&key)
            && *made_in == generation
        {
            return Ok(Arc::clone(link));
        }
        let args = Json::Array(type_args.iter().map(|t| (t.json)()).collect()).to_string();
        let name = self.program.functions[index].name;
        let (id, entry) =
            shared
                .instantiate(generic.id, &args)?
                .map_err(|message| Error::Refused {
                    message: format!("`{name}` cannot be instantiated with {args}: {message}"),
                })?;
        // The substituted signature reaches the type arguments' classes: one
        // the SDK reads differently is never sent or read.
        let mut mentioned = Vec::new();
        for p in entry["params"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            check::mentions(&DescribedTy::parse(&p["type"]), &mut mentioned);
        }
        let returns = DescribedTy::parse(&entry["returns"]);
        check::mentions(&returns, &mut mentioned);
        if let Some(reason) = self.reached_type_error(mentioned) {
            return Err(Error::Sdk(SdkError::new(format!(
                "`{name}` cannot be called: {reason}"
            ))));
        }
        let throws =
            (!entry["throws"].is_null()).then(|| Arc::new(DescribedTy::parse(&entry["throws"])));
        let link = Arc::new(FunctionLink {
            id,
            returns: Arc::new(returns),
            throws,
        });
        lock(&self.derived).insert(key, (generation, Arc::clone(&link)));
        Ok(link)
    }
}

/// A literal value as shapes spell it.
pub(crate) fn literal_spelling(value: &Json) -> String {
    shape::literal(value)
}

/// The signature shapes compared at load time. A shape is a compact type
/// string; the generator writes the same string from the BAML types the SDK
/// was generated from. It covers what the straight-line codecs rely on:
/// parameter names, order and defaults; each type's structure; literal
/// values; union members in order; every class with its fields (names and
/// types) and every enum with its variants, spelled in full the first time
/// it appears in the shape and by name after that (repeats and recursion),
/// with no depth limit.
mod shape {
    use std::fmt::Write as _;

    use serde_json::Value as Json;

    use super::{super::value::DescribedTy, Linked, TypeKind};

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
            let _ = write!(out, "{}:", p["name"].as_str().unwrap_or(""));
            write_ty(&mut out, &DescribedTy::parse(&p["type"]), linked);
        }
        out.push_str(")->");
        write_ty(&mut out, &DescribedTy::parse(&f["returns"]), linked);
        out
    }

    /// A class's or enum's own shape: the fields with their names and types
    /// (every class and enum inside by name only), or the variants in order.
    pub(super) fn of_type(id: u32, linked: &Linked) -> String {
        let mut out = String::new();
        match linked.described(id).map(|d| &d.kind) {
            Some(TypeKind::Class(fields)) => {
                out.push('{');
                for (i, (name, fty)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{name}:");
                    write_ty(&mut out, fty, linked);
                }
                out.push('}');
            }
            Some(TypeKind::Enum(variants)) => {
                let _ = write!(out, "#({})", variants.join(","));
            }
            Some(TypeKind::Interface(fields)) => {
                out.push_str("interface{");
                for (i, (name, fty)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{name}:");
                    write_ty(&mut out, fty, linked);
                }
                out.push('}');
            }
            Some(TypeKind::Opaque | TypeKind::Other) | None => out.push_str("!opaque"),
        }
        out
    }

    /// A literal value: a string in Rust's `Debug` form, a number or a bool
    /// as written (the generator spells them the same way).
    pub(super) fn literal(value: &Json) -> String {
        match value {
            Json::String(s) => format!("{s:?}"),
            Json::Number(n) => match n.as_i64() {
                Some(i) => i.to_string(),
                None => n.as_f64().map_or_else(|| n.to_string(), |f| f.to_string()),
            },
            Json::Bool(b) => b.to_string(),
            other => other.to_string(),
        }
    }

    fn write_ty(out: &mut String, ty: &DescribedTy, linked: &Linked) {
        match ty {
            DescribedTy::Int => out.push_str("int"),
            DescribedTy::Float => out.push_str("float"),
            DescribedTy::Bool => out.push_str("bool"),
            DescribedTy::Null => out.push_str("null"),
            DescribedTy::String => out.push_str("string"),
            DescribedTy::Bytes => out.push_str("bytes"),
            DescribedTy::BigInt => out.push_str("bigint"),
            DescribedTy::Literal(value) => {
                let _ = write!(out, "lit:{}", literal(value));
            }
            DescribedTy::BigIntLiteral(value) => {
                let _ = write!(out, "lit:{value}n");
            }
            // Classes and enums by name: their bodies have their own shape.
            DescribedTy::Class(id) | DescribedTy::Enum(id) | DescribedTy::EnumVariant(id, _) => {
                let name = linked.described(*id).map_or("?", |d| d.qualified.as_str());
                let _ = write!(out, "@{name}");
            }
            DescribedTy::Generic(id, args) => {
                let name = linked.described(*id).map_or("?", |d| d.qualified.as_str());
                let _ = write!(out, "@{name}<");
                for (i, t) in args.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_ty(out, t, linked);
                }
                out.push('>');
            }
            DescribedTy::TypeParam(i) => {
                let _ = write!(out, "${i}");
            }
            DescribedTy::Optional(inner) => {
                write_ty(out, inner, linked);
                out.push('?');
            }
            DescribedTy::List(inner) => {
                write_ty(out, inner, linked);
                out.push_str("[]");
            }
            DescribedTy::Map(k, v) => {
                out.push_str("map<");
                write_ty(out, k, linked);
                out.push(',');
                write_ty(out, v, linked);
                out.push('>');
            }
            DescribedTy::Tuple(items) => {
                out.push('(');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_ty(out, item, linked);
                }
                out.push(')');
            }
            DescribedTy::Union(members) => {
                out.push('<');
                for (i, m) in members.iter().enumerate() {
                    if i > 0 {
                        out.push('|');
                    }
                    write_ty(out, m, linked);
                }
                out.push('>');
            }
            DescribedTy::Alias { body, .. } => write_ty(out, body, linked),
            DescribedTy::Interface(id, args, _) => {
                let name = linked.described(*id).map_or("?", |d| d.qualified.as_str());
                let _ = write!(out, "@{name}");
                if !args.is_empty() {
                    out.push('<');
                    for (i, t) in args.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        write_ty(out, t, linked);
                    }
                    out.push('>');
                }
            }
            DescribedTy::Dynamic | DescribedTy::RecursiveAlias(_) => {
                out.push_str("unknown");
            }
            DescribedTy::HostValue => out.push_str("hostvalue"),
            DescribedTy::Function {
                params: Some(params),
                returns,
                throws,
            } => {
                out.push_str("fn(");
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_ty(out, p, linked);
                }
                out.push_str(")->");
                write_ty(out, returns, linked);
                out.push_str("^{");
                write_ty(out, throws, linked);
                out.push('}');
            }
            DescribedTy::Function { params: None, .. } => out.push_str("!function"),
            DescribedTy::Future(of, throws) => {
                out.push_str("future(");
                write_ty(out, of, linked);
                out.push_str(")^{");
                write_ty(out, throws, linked);
                out.push('}');
            }
            DescribedTy::Other(kind) if kind == "never" => out.push_str("never"),
            DescribedTy::Other(kind) => {
                let _ = write!(out, "!{kind}");
            }
        }
    }
}

// Without the Unix event thread, the event functions are bound but unused.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Clone, Copy)]
pub(crate) struct Api {
    pub(crate) call: CallFn,
    pub(crate) call_sync: CallSyncFn,
    pub(crate) take: TakeFn,
    pub(crate) cancel: CancelFn,
    pub(crate) wake_fd: WakeFdFn,
    pub(crate) next_event: NextEventFn,
    pub(crate) stats: DescribeFn,
    pub(crate) interface_digest: InterfaceDigestFn,
    pub(crate) release: ReleaseFn,
    pub(crate) host_reply: HostReplyFn,
    pub(crate) reply_sync: ReplySyncFn,
    /// `baml_lib_instantiate` (generic functions), absent from libraries
    /// built before it.
    pub(crate) instantiate: Option<InstantiateFn>,
    /// `baml_lib_sysop_complete` (host-delegated sysops), absent from
    /// libraries built before it.
    pub(crate) sysop_complete: Option<SysopCompleteFn>,
    // Bridge3 flat handle ops (Format v7).
    pub(crate) last_error: LastErrorFn,
    pub(crate) alloc: AllocFn,
    pub(crate) alloc_typed: AllocTypedFn,
    pub(crate) field_get: FieldGetFn,
    pub(crate) field_set: FieldSetFn,
    pub(crate) list_len: ContainerLenFn,
    pub(crate) list_get: ListGetFn,
    pub(crate) list_set: ListSetFn,
    pub(crate) list_insert: ListSetFn,
    pub(crate) list_push: ListPushFn,
    pub(crate) list_pop: ListPopFn,
    pub(crate) list_remove: ListGetFn,
    pub(crate) list_slice: ListSliceFn,
    pub(crate) list_clear: ContainerClearFn,
    pub(crate) map_len: ContainerLenFn,
    pub(crate) map_has: MapHasFn,
    pub(crate) map_get: MapGetFn,
    pub(crate) map_set: MapSetFn,
    pub(crate) map_delete: MapGetFn,
    pub(crate) map_keys: ListPopFn,
    pub(crate) map_entries: ListPopFn,
    pub(crate) map_clear: ContainerClearFn,
    pub(crate) tuple_len: ContainerLenFn,
    pub(crate) tuple_get: ListGetFn,
    pub(crate) handle_retain: HandleRetainFn,
    pub(crate) handle_kind: HandleKindFn,
    pub(crate) handle_type_id: HandleTypeIdFn,
    pub(crate) handle_type: Option<HandleTypeFn>,
    pub(crate) realized_type: Option<RealizedTypeFn>,
    pub(crate) handle_is_type: Option<HandleIsTypeFn>,
    pub(crate) handle_same: HandleSameFn,
    pub(crate) handle_downgrade: HandleDowngradeFn,
    pub(crate) handle_upgrade: HandleUpgradeFn,
    pub(crate) handle_weak_release: HandleWeakReleaseFn,
    pub(crate) repr: ListPopFn,
    pub(crate) future_await: FutureAwaitFn,
    pub(crate) future_cancel: FutureCancelFn,
}

/// A host call that arrived as an event for an async call still running:
/// the call's future runs the closure.
struct QueuedHostCall {
    reply: u64,
    host_fn: u64,
    bytes: Vec<u8>,
    /// Open from the event's receipt until the arguments are read.
    window: Window,
}

#[cfg_attr(not(unix), allow(dead_code))]
enum Slot {
    Pending {
        waker: Option<Waker>,
        host_calls: Vec<QueuedHostCall>,
    },
    /// The result, the decode window opened when it arrived (the library's
    /// drop notice for a host value in it comes after it), and the host
    /// calls still queued then: they come from tasks the call spawned,
    /// which outlive it, and are answered all the same.
    Done(u32, Vec<u8>, Window, Vec<QueuedHostCall>),
    /// The event thread stopped before the call finished.
    Failed(String),
    /// The future was dropped before the call finished (and the call was
    /// cancelled): its result, when it comes, is read only to release the
    /// handles in it.
    Abandoned(Drain),
}

/// What reading an abandoned result needs: the result's described type
/// (`None`: self-describing, a call through a function value) and the
/// declared throws type (so union members in a thrown value are decoded and
/// their handles released).
#[derive(Clone)]
struct Drain {
    linked: Arc<Linked>,
}

impl Drain {
    /// Reads a flat Format v7 slot nobody will take, releasing any handle in it.
    fn run(&self, status: u32, bytes: &[u8]) {
        if matches!(status, RETURNED | THREW | PANICKED) {
            let mut r = Reader::new(bytes, &self.linked);
            let _ = decode_dynamic(&mut r);
        }
    }
}

#[derive(Default)]
struct Calls {
    slots: HashMap<u64, Slot>,
    /// Whether an event thread runs now.
    reader_running: bool,
    /// Why the last event thread stopped, and the library generation it
    /// served. No async call starts until the library reports another
    /// generation (it was started again).
    stopped: Option<(Option<u64>, String)>,
}

/// The process-wide state of one loaded library image, shared by every
/// [`Library`] that loads it (several generated SDKs, or a direct load):
/// the bound C functions, the one table of async calls in flight, and the
/// one event thread. The handle is never closed (`baml_lib.h`: dlclose is
/// unsupported), so this lives as long as the process.
pub(crate) struct Shared {
    api: Api,
    calls: Mutex<Calls>,
    lib: libloading::Library,
    /// The first SDK's tables linked to this image: they encode the answer
    /// to a host call whose host function is already gone.
    fallback: std::sync::OnceLock<Arc<Linked>>,
    /// The last running generation seen on this library image, so a shutdown
    /// or restart retires the old generation's host registrations even if no
    /// event thread observed it first.
    last_generation: Mutex<Option<u64>>,
    /// Host-delegated sysop handlers registered at initialization.
    sysops: SysopRuntime,
}

/// Every library image this process loaded, keyed by the address of its
/// `baml_lib_call` (the same file loaded twice is one image).
static LOADED: Mutex<Vec<&'static Shared>> = Mutex::new(Vec::new());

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

/// Wakes a waker, so a waker that panics cannot take a thread down with it.
fn wake(waker: Waker) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker.wake()));
}

impl Shared {
    /// The shared state of the library at `path`, loading and starting it
    /// the first time this process sees that image.
    fn get(path: &Path, init_config: Option<InitConfig>) -> Result<&'static Shared, SdkError> {
        // SAFETY: loading a shared library runs its initializers; a library
        // built by `baml build --shared` has none beyond Rust's.
        // `libloading` opens it with RTLD_LOCAL, as `baml_lib.h` asks.
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| {
            SdkError::new(format!(
                "cannot load the BAML library {}: {e}",
                path.display()
            ))
        })?;
        let api = Api {
            call: symbol(&lib, b"baml_lib_call")?,
            call_sync: symbol(&lib, b"baml_lib_call_sync")?,
            take: symbol(&lib, b"baml_lib_take")?,
            cancel: symbol(&lib, b"baml_lib_cancel")?,
            wake_fd: symbol(&lib, b"baml_lib_wake_fd")?,
            next_event: symbol(&lib, b"baml_lib_next_event")?,
            stats: symbol(&lib, b"baml_lib_stats")?,
            interface_digest: symbol(&lib, b"baml_lib_interface_digest")?,
            release: symbol(&lib, b"baml_lib_release")?,
            host_reply: symbol(&lib, b"baml_lib_host_reply")?,
            reply_sync: symbol(&lib, b"baml_lib_reply_sync")?,
            instantiate: symbol(&lib, b"baml_lib_instantiate").ok(),
            sysop_complete: symbol(&lib, b"baml_lib_sysop_complete").ok(),
            last_error: symbol(&lib, b"baml_lib_last_error")?,
            alloc: symbol(&lib, b"baml_lib_alloc")?,
            alloc_typed: symbol(&lib, b"baml_lib_alloc_typed")?,
            field_get: symbol(&lib, b"baml_lib_field_get")?,
            field_set: symbol(&lib, b"baml_lib_field_set")?,
            list_len: symbol(&lib, b"baml_lib_list_len")?,
            list_get: symbol(&lib, b"baml_lib_list_get")?,
            list_set: symbol(&lib, b"baml_lib_list_set")?,
            list_insert: symbol(&lib, b"baml_lib_list_insert")?,
            list_push: symbol(&lib, b"baml_lib_list_push")?,
            list_pop: symbol(&lib, b"baml_lib_list_pop")?,
            list_remove: symbol(&lib, b"baml_lib_list_remove")?,
            list_slice: symbol(&lib, b"baml_lib_list_slice")?,
            list_clear: symbol(&lib, b"baml_lib_list_clear")?,
            map_len: symbol(&lib, b"baml_lib_map_len")?,
            map_has: symbol(&lib, b"baml_lib_map_has")?,
            map_get: symbol(&lib, b"baml_lib_map_get")?,
            map_set: symbol(&lib, b"baml_lib_map_set")?,
            map_delete: symbol(&lib, b"baml_lib_map_delete")?,
            map_keys: symbol(&lib, b"baml_lib_map_keys")?,
            map_entries: symbol(&lib, b"baml_lib_map_entries")?,
            map_clear: symbol(&lib, b"baml_lib_map_clear")?,
            tuple_len: symbol(&lib, b"baml_lib_tuple_len")?,
            tuple_get: symbol(&lib, b"baml_lib_tuple_get")?,
            handle_retain: symbol(&lib, b"baml_lib_handle_retain")?,
            handle_kind: symbol(&lib, b"baml_lib_handle_kind")?,
            handle_type_id: symbol(&lib, b"baml_lib_handle_type_id")?,
            handle_type: symbol(&lib, b"baml_lib_handle_type").ok(),
            realized_type: symbol(&lib, b"baml_lib_realized_type").ok(),
            handle_is_type: symbol(&lib, b"baml_lib_handle_is_type").ok(),
            handle_same: symbol(&lib, b"baml_lib_handle_same")?,
            handle_downgrade: symbol(&lib, b"baml_lib_handle_downgrade")?,
            handle_upgrade: symbol(&lib, b"baml_lib_handle_upgrade")?,
            handle_weak_release: symbol(&lib, b"baml_lib_handle_weak_release")?,
            repr: symbol(&lib, b"baml_lib_repr")?,
            future_await: symbol(&lib, b"baml_lib_future_await")?,
            future_cancel: symbol(&lib, b"baml_lib_future_cancel")?,
        };
        let init: InitFn = symbol(&lib, b"baml_lib_init")?;
        let key = api.call as usize;
        let mut loaded = LOADED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(shared) = loaded.iter().find(|s| s.api.call as usize == key) {
            if init_config
                .as_ref()
                .is_some_and(InitConfig::has_custom_config)
            {
                return Err(SdkError::new(
                    "the BAML library is already initialized; call init_with_config before any BAML call",
                ));
            }
            // Same image: dropping this second handle only lowers dlopen's
            // count; the first handle keeps it loaded.
            return Ok(shared);
        }
        let init_config = init_config.unwrap_or_default();
        let (sysop_flags, sysop_policy_mask) = init_config.encode_policy();
        let env_overrides_json = init_config.encode_env_overrides()?;
        let (env_ptr, env_len) = match &env_overrides_json {
            Some(bytes) if !bytes.is_empty() => (bytes.as_ptr(), bytes.len()),
            _ => (std::ptr::null(), 0),
        };
        let config = Config {
            size: u32::try_from(size_of::<Config>()).unwrap_or(0),
            workers: init_config.workers,
            max_calls: init_config.max_calls,
            sysop_flags,
            sysop_policy_mask,
            env_overrides: env_ptr,
            env_overrides_len: env_len,
        };
        let mut err = vec![0u8; 4096];
        let mut err_len = 0usize;
        // SAFETY: valid config, env_overrides buffer, and error buffer for the
        // duration of the call.
        let rc = unsafe {
            init(
                &raw const config,
                err.as_mut_ptr(),
                err.len(),
                &raw mut err_len,
            )
        };
        drop(env_overrides_json);
        if rc == ALREADY {
            return Err(SdkError::new(format!(
                "the BAML library {} is already initialized in this process by another SDK; \
                 each SDK must load its own library file",
                path.display()
            )));
        }
        if rc != OK {
            // A library that started threads before failing must not be
            // unloaded either.
            std::mem::forget(lib);
            err.truncate(err_len.min(err.len()));
            return Err(SdkError::new(format!(
                "the BAML library did not start (code {rc}): {}",
                String::from_utf8_lossy(&err)
            )));
        }
        let sysops = init_config.into_runtime();
        let needs_reader = sysops.needs_reader();
        let shared: &'static Shared = Box::leak(Box::new(Shared {
            api,
            calls: Mutex::new(Calls::default()),
            lib,
            fallback: std::sync::OnceLock::new(),
            last_generation: Mutex::new(None),
            sysops,
        }));
        let _ = shared.observe_generation();
        loaded.push(shared);
        drop(loaded);
        if needs_reader {
            shared.start_reader()?;
        }
        Ok(shared)
    }

    /// Identity of this loaded image in the process.
    fn load_id(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    /// Lowercase hex encoding of the 32-byte SHA-256 `baml_lib_interface_digest`.
    fn interface_digest_hex(&self) -> String {
        let mut digest = [0u8; 32];
        // SAFETY: `digest` holds 32 writable bytes.
        let n = unsafe { (self.api.interface_digest)(digest.as_mut_ptr(), digest.len()) };
        if n != 32 {
            return String::new();
        }
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }

    fn describe(&self) -> Result<Json, SdkError> {
        let describe: DescribeFn = symbol(&self.lib, b"baml_lib_describe")?;
        // SAFETY: a null buffer asks for the length.
        let n = unsafe { describe(std::ptr::null_mut(), 0) };
        let mut doc = vec![0u8; n];
        // SAFETY: `doc` holds `n` writable bytes.
        let written = unsafe { describe(doc.as_mut_ptr(), n) };
        doc.truncate(written.min(n));
        let doc: Json = serde_json::from_slice(&doc)
            .map_err(|e| SdkError::new(format!("the BAML library's describe is not JSON: {e}")))?;
        match doc["format"].as_u64() {
            Some(FORMAT) => Ok(doc),
            other => Err(SdkError::new(format!(
                "the BAML library uses byte format {}, this SDK reads format {FORMAT}",
                other.map_or_else(|| "(none)".to_string(), |f| f.to_string())
            ))),
        }
    }

    fn calls(&self) -> std::sync::MutexGuard<'_, Calls> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The library's counters as JSON (`calls_in_flight`, `generation`, ...).
    fn stats(&self) -> String {
        // SAFETY: a null buffer asks for the length.
        let mut n = unsafe { (self.api.stats)(std::ptr::null_mut(), 0) };
        loop {
            let mut out = vec![0u8; n];
            // SAFETY: `out` holds `n` writable bytes.
            let written = unsafe { (self.api.stats)(out.as_mut_ptr(), n) };
            // The counters can grow between the two calls: copy again.
            if written <= n {
                out.truncate(written);
                return String::from_utf8_lossy(&out).into_owned();
            }
            n = written;
        }
    }

    /// The library's generation: a counter that goes up at every successful
    /// `baml_lib_init` in the process and never repeats. `None` from a
    /// library that does not report it or is shut down.
    fn generation(&self) -> Option<u64> {
        serde_json::from_str::<Json>(&self.stats()).ok()?["generation"].as_u64()
    }

    /// Reads the current generation and retires any earlier generation of this
    /// image that has been replaced or confirmed shut down.
    fn observe_generation(&self) -> Option<u64> {
        // Hold `last_generation` while sampling `stats()` so two concurrent
        // observations cannot apply out of order and retire a newer generation.
        let (current, retired) = {
            let mut last = lock(&self.last_generation);
            let raw = self.stats();
            let shut_down = raw.is_empty();
            let current = (!shut_down)
                .then(|| serde_json::from_str::<Json>(&raw).ok()?["generation"].as_u64())
                .flatten();
            let old = *last;
            let retired = match (old, current) {
                (Some(prev), Some(now)) if now > prev => {
                    *last = Some(now);
                    Some(Some(prev))
                }
                (Some(prev), None) if shut_down => {
                    *last = None;
                    Some(Some(prev))
                }
                (None, Some(now)) => {
                    *last = Some(now);
                    None
                }
                _ => None,
            };
            (current, retired)
        };
        if let Some(prev) = retired {
            super::host::retire_generation(super::host::Generation {
                load: self.load_id(),
                generation: prev,
            });
        }
        current
    }

    /// `baml_lib_instantiate`: the derived function of generic function
    /// `func` for `type_args` (a JSON array), and its description. `Err` is
    /// the library's refusal (`Ok(Err)`) or an SDK error.
    fn instantiate(
        &self,
        func: u64,
        type_args: &str,
    ) -> Result<Result<(u64, Json), String>, SdkError> {
        let Some(instantiate) = self.api.instantiate else {
            return Err(SdkError::new(
                "the BAML library was built before generic functions could be called \
                 from a host (it has no `baml_lib_instantiate`); repack it",
            ));
        };
        let mut out = vec![0u8; 4096];
        loop {
            let (mut derived, mut len) = (0u64, 0usize);
            // SAFETY: `type_args` and `out` are valid for their lengths; the
            // two out-pointers are valid.
            let rc = unsafe {
                instantiate(
                    func,
                    type_args.as_ptr(),
                    type_args.len(),
                    &raw mut derived,
                    out.as_mut_ptr(),
                    out.len(),
                    &raw mut len,
                )
            };
            match rc {
                OK => {
                    out.truncate(len);
                    let entry = serde_json::from_slice(&out).map_err(|e| {
                        SdkError::new(format!(
                            "the library's description of a derived function: {e}"
                        ))
                    })?;
                    return Ok(Ok((derived, entry)));
                }
                TOO_SMALL => out.resize(len, 0),
                NOT_INSTANTIABLE => {
                    out.truncate(len.min(out.len()));
                    return Ok(Err(String::from_utf8_lossy(&out).into_owned()));
                }
                rc => {
                    return Err(SdkError::new(format!("baml_lib_instantiate failed ({rc})")));
                }
            }
        }
    }

    /// Makes sure an event thread serves the library's current generation.
    /// After a thread stopped, a new one starts only once the library was
    /// started again (another generation).
    fn start_reader(&'static self) -> Result<(), SdkError> {
        #[cfg(unix)]
        {
            if self.calls().reader_running {
                return Ok(());
            }
            let generation = self.observe_generation();
            let mut calls = self.calls();
            if calls.reader_running {
                return Ok(());
            }
            if let Some((stopped, reason)) = &calls.stopped
                && (generation.is_none() || generation == *stopped)
            {
                return Err(SdkError::new(format!(
                    "the BAML library's event thread stopped: {reason}"
                )));
            }
            // SAFETY: plain query.
            let fd = unsafe { (self.api.wake_fd)() };
            if fd < 0 {
                return Err(SdkError::new("the BAML library is not running"));
            }
            std::thread::Builder::new()
                .name("baml-native-events".to_string())
                .spawn(move || self.run_reader(fd, generation))
                .map_err(|e| SdkError::new(format!("cannot start the event thread: {e}")))?;
            calls.reader_running = true;
            calls.stopped = None;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(SdkError::new(
                "async calls and callbacks on the native back end need a Unix platform for \
                 now; call the `_sync` functions",
            ))
        }
    }

    /// The event thread. When it has to stop (the library shut down, an
    /// unknown return code, a poll error, a panic), every call still in
    /// flight fails with the reason and no async call starts after that.
    #[cfg(unix)]
    fn run_reader(&'static self, fd: c_int, generation: Option<u64>) {
        super::host::mark_event_thread();
        let (reason, retired) = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.read_events(fd, generation)
        })) {
            Ok((reason, retired)) => (reason, retired),
            Err(_) => {
                // Only retire registrations if the library actually shut down
                // or moved on to another generation.
                let confirmed = self.stats().is_empty()
                    || (generation.is_some() && self.generation() != generation);
                ("the event thread panicked".to_string(), confirmed)
            }
        };
        self.stop(generation, &reason, retired);
    }

    /// Takes every queued event and acts on it; waits on the wake
    /// descriptor when the queue is empty. Returns why it stopped and whether
    /// shutdown or generation replacement was confirmed.
    #[cfg(unix)]
    fn read_events(&'static self, fd: c_int, generation: Option<u64>) -> (String, bool) {
        const SMALL: usize = 64 * 1024;
        const CHECK: std::time::Duration = std::time::Duration::from_secs(1);
        let mut buf = vec![0u8; SMALL];
        let mut checked = std::time::Instant::now();
        loop {
            loop {
                let mut ev = Event::default();
                // SAFETY: `buf` is valid for its length.
                let rc = unsafe { (self.api.next_event)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
                match rc {
                    OK => {
                        let len = usize::try_from(ev.len).unwrap_or(0).min(buf.len());
                        self.event(&ev, &buf[..len], generation);
                        if buf.len() > 16 * SMALL {
                            buf = vec![0u8; SMALL];
                        }
                    }
                    TOO_SMALL => buf.resize(usize::try_from(ev.len).unwrap_or(0), 0),
                    EMPTY => break,
                    // BAML_LIB_ERR_NOT_INITIALIZED: shut down since the last poll.
                    -1 => return ("the library shut down".to_string(), true),
                    rc => return (format!("baml_lib_next_event returned {rc}"), false),
                }
            }
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd. A timeout, because on macOS closing
            // the descriptor (`baml_lib_shutdown`) does not wake `poll`.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, 1000) };
            // At least once a second, even while events keep coming: has the
            // library shut down, or shut down and started again? The wake
            // descriptor's number can be reused by the new start, so the
            // generation is what tells.
            if rc == 0 || checked.elapsed() >= CHECK {
                checked = std::time::Instant::now();
                // SAFETY: plain query; -1 once the library shut down.
                if unsafe { (self.api.wake_fd)() } != fd {
                    return ("the library shut down".to_string(), true);
                }
                if generation.is_some() && self.generation() != generation {
                    return (
                        "the library was shut down and started again".to_string(),
                        true,
                    );
                }
            }
            if rc == 0 {
                continue;
            }
            if rc < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return (
                    format!("polling the library's wake descriptor failed: {error}"),
                    false,
                );
            }
            if pfd.revents & (libc::POLLNVAL | libc::POLLERR | libc::POLLHUP) != 0 {
                return (
                    "the library's wake descriptor closed (the library shut down)".to_string(),
                    true,
                );
            }
        }
    }

    /// One event. Kinds this crate does not know (a later library's) are
    /// skipped.
    #[cfg(unix)]
    fn event(&'static self, ev: &Event, bytes: &[u8], generation: Option<u64>) {
        match ev.kind {
            EVENT_FINISHED => self.deliver(ev.call, ev.status, bytes.to_vec()),
            EVENT_HOST_CALL => self.host_call(ev.call, ev.reply, ev.host_fn, bytes),
            EVENT_HOST_FN_DROPPED => super::host::host_fn_dropped(ev.host_fn),
            EVENT_HOST_VALUE_DROPPED => super::host::host_value_dropped(
                ev.host_fn,
                super::host::Generation {
                    load: self.load_id(),
                    generation,
                },
            ),
            EVENT_SYSOP => {
                if let Some(complete) = self.api.sysop_complete {
                    let op_id = u32::try_from(ev.reply).unwrap_or(0);
                    let kind_raw = (ev.host_fn & 0xFFFF_FFFF) as u32;
                    let verb = (ev.host_fn >> 32) as u32;
                    self.sysops.dispatch(op_id, kind_raw, verb, bytes, complete);
                }
            }
            // Today's Rust back end installs no handler for failures nobody
            // awaited: nothing is reported.
            _ => {}
        }
    }

    /// A host call that came as an event: the future of the async call
    /// running the code answers it, in its caller's task. A host call of a
    /// call that already returned (a task it left running), or of a sync
    /// call's spawned task, runs on the host-call threads; one of a call
    /// whose future was dropped (cancelled) is answered as cancelled. Every
    /// host call gets one reply, and no user code runs on this thread.
    #[cfg(unix)]
    fn host_call(&'static self, call: u64, reply: u64, host_fn: u64, bytes: &[u8]) {
        let window = Window::open();
        let waker = {
            let mut calls = self.calls();
            match calls.slots.get_mut(&call) {
                Some(Slot::Pending { waker, host_calls }) => {
                    host_calls.push(QueuedHostCall {
                        reply,
                        host_fn,
                        bytes: bytes.to_vec(),
                        window,
                    });
                    waker.take()
                }
                // The caller gave the call up (and cancelled it): the host
                // call is answered as cancelled, no closure runs.
                Some(Slot::Abandoned(drain)) => {
                    let linked = Arc::clone(&drain.linked);
                    drop(calls);
                    drop(window);
                    self.send_reply(reply, host_fn, super::host::Reply::cancelled(&linked));
                    return;
                }
                _ => {
                    drop(calls);
                    self.orphan(reply, host_fn, bytes.to_vec(), window);
                    return;
                }
            }
        };
        if let Some(waker) = waker {
            wake(waker);
        }
    }

    /// Runs a host call of a call that already returned, on the host-call
    /// threads: the closure (a sync one runs there), then its future.
    fn orphan(&'static self, reply: u64, host_fn: u64, bytes: Vec<u8>, window: Window) {
        let Some(linked) = super::host::linked_of(host_fn).or_else(|| self.fallback.get().cloned())
        else {
            // No SDK linked to this image: nothing registered a host
            // function, so the library has no host call to wait for.
            return;
        };
        super::host::ORPHANS.spawn(async move {
            let future = super::host::dispatch(host_fn, &bytes, &linked);
            drop(window);
            let answer = future.await;
            self.send_reply(reply, host_fn, answer);
        });
    }

    /// Answers host calls of a call that ended on the host-call threads:
    /// queued ones are dispatched there, running ones polled there.
    fn orphan_all(
        &'static self,
        queued: Vec<QueuedHostCall>,
        running: Vec<(u64, u64, super::host::HostFuture)>,
    ) {
        for q in queued {
            self.orphan(q.reply, q.host_fn, q.bytes, q.window);
        }
        for (reply, host_fn, future) in running {
            super::host::ORPHANS.spawn(async move {
                let answer = future.await;
                self.send_reply(reply, host_fn, answer);
            });
        }
    }

    /// Answers a host call that came as an event. A reply the library does
    /// not take (the call ended meanwhile) gives back what it sent; the
    /// handles in one it takes are kept until the host function is dropped.
    fn send_reply(&self, reply: u64, host_fn: u64, answer: super::host::Reply) {
        // SAFETY: `bytes` is valid for its length during the call.
        let rc = unsafe {
            (self.api.host_reply)(
                reply,
                answer.status,
                answer.bytes.as_ptr(),
                answer.bytes.len(),
            )
        };
        // Accepted, the library keeps what the reply names valid until it
        // has read it: the handles can go now.
        if rc == OK {
            let _ = host_fn;
            drop(answer.sent.pins);
        } else {
            answer.sent.undo();
        }
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn deliver(&self, call: u64, status: u32, bytes: Vec<u8>) {
        let waker = {
            let mut calls = self.calls();
            match calls.slots.get_mut(&call) {
                Some(Slot::Pending { waker, host_calls }) => {
                    // Host calls still queued stay with the result: the
                    // call's future answers them.
                    let host_calls = std::mem::take(host_calls);
                    let waker = waker.take();
                    calls
                        .slots
                        .insert(call, Slot::Done(status, bytes, Window::open(), host_calls));
                    waker
                }
                Some(Slot::Abandoned(_)) => {
                    if let Some(Slot::Abandoned(drain)) = calls.slots.remove(&call) {
                        drop(calls);
                        drain.run(status, &bytes);
                    }
                    None
                }
                // Not ours.
                _ => None,
            }
        };
        if let Some(waker) = waker {
            wake(waker);
        }
    }

    /// Fails every call in flight with `reason`, and refuses new async
    /// calls until the library reports another generation than `generation`.
    /// When `retired` is true (confirmed shutdown or generation replacement),
    /// retires every host callback and host value send registered for that
    /// generation.
    #[cfg_attr(not(unix), allow(dead_code))]
    fn stop(&self, generation: Option<u64>, reason: &str, retired: bool) {
        // What the slots held is dropped after the lock: a waker or a
        // queued host call can hold user values.
        let mut gone: Vec<Slot> = Vec::new();
        let wakers: Vec<Waker> = {
            let mut calls = self.calls();
            calls.reader_running = false;
            calls.stopped = Some((generation, reason.to_string()));
            let abandoned: Vec<u64> = calls
                .slots
                .iter()
                .filter(|(_, slot)| matches!(slot, Slot::Abandoned(_)))
                .map(|(id, _)| *id)
                .collect();
            for id in abandoned {
                gone.extend(calls.slots.remove(&id));
            }
            let mut wakers = Vec::new();
            for slot in calls.slots.values_mut() {
                if matches!(slot, Slot::Pending { .. }) {
                    let old = std::mem::replace(slot, Slot::Failed(reason.to_string()));
                    if let Slot::Pending { waker, host_calls } = old {
                        wakers.extend(waker);
                        gone.push(Slot::Pending {
                            waker: None,
                            host_calls,
                        });
                    }
                }
            }
            wakers
        };
        drop(gone);
        if retired {
            {
                let mut last = lock(&self.last_generation);
                if *last == generation {
                    *last = None;
                }
            }
            super::host::retire_generation(super::host::Generation {
                load: self.load_id(),
                generation,
            });
        }
        for waker in wakers {
            wake(waker);
        }
    }
}

/// One SDK's view of a loaded library: the shared image, and the SDK's
/// tables linked to that library's ids.
pub struct Library {
    linked: Arc<Linked>,
}

impl Library {
    /// Loads the library at `path` (or reuses it, when this process already
    /// loaded that file), starts it, and links `program` to it.
    pub fn load(path: &Path, program: &'static Program) -> Result<Self, SdkError> {
        Self::load_with_config(path, program, InitConfig::new())
    }

    /// Loads the library at `path` with custom runtime and sysop configuration,
    /// starts it, and links `program` to it.
    pub fn load_with_config(
        path: &Path,
        program: &'static Program,
        config: InitConfig,
    ) -> Result<Self, SdkError> {
        let shared = Shared::get(path, Some(config))?;
        let doc = shared.describe()?;
        let linked = Arc::new(Linked::new(program, &doc, Some(shared)));
        let _ = shared.fallback.set(Arc::clone(&linked));
        Ok(Self { linked })
    }

    /// The library's counters as JSON (`calls_in_flight`, ...).
    pub fn stats(&self) -> String {
        self.linked.shared().map(Shared::stats).unwrap_or_default()
    }

    /// Runtime ABI metadata (`format`, `capabilities`, `interface_digest`, `handles`).
    pub fn abi_info(&self) -> AbiInfo {
        self.linked.abi_info().clone()
    }

    /// The linked runtime tables, used by generated `*Ref` constructors and helpers.
    #[doc(hidden)]
    pub fn linked(&self) -> &Arc<Linked> {
        &self.linked
    }

    /// Why the SDK's function number `index` cannot be called, if it cannot.
    pub fn function_error(&self, index: usize) -> Option<String> {
        self.linked.function(index).err().map(|e| e.to_string())
    }

    /// Every function of the SDK that cannot be called against this library
    /// (missing, or with another signature), with the reason.
    pub fn link_errors(&self) -> Vec<String> {
        self.linked.link_errors()
    }

    /// Runs a call on the calling thread (`baml_lib_call_sync`).
    #[doc(hidden)]
    pub fn call_sync<T, E>(
        &self,
        function: usize,
        options: super::CallOptions,
        encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
        thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
    ) -> Result<T, Error<E>> {
        let link = self.linked.function(function)?;
        let (id, throws) = (link.id, link.throws.clone());
        call_target_sync_inner(
            &self.linked,
            TARGET_EXPORT,
            id,
            None,
            throws.as_deref(),
            options,
            encode,
            decode,
            thrown,
        )
    }

    /// [`call_sync`](Self::call_sync) of generic function `function`
    /// instantiated with `type_args` (the derived function, made once per
    /// library generation).
    #[doc(hidden)]
    pub fn call_generic_sync<T, E>(
        &self,
        function: usize,
        type_args: &[super::TypeArg],
        options: super::CallOptions,
        encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
        thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
    ) -> Result<T, Error<E>> {
        let link = self.linked.derived(function, type_args)?;
        call_target_sync_inner(
            &self.linked,
            TARGET_EXPORT,
            link.id,
            None,
            link.throws.as_deref(),
            options,
            encode,
            decode,
            thrown,
        )
    }

    /// [`call`](Self::call) of generic function `function` instantiated
    /// with `type_args`.
    #[doc(hidden)]
    pub async fn call_generic<T, E>(
        &'static self,
        function: usize,
        type_args: &[super::TypeArg],
        options: super::CallOptions,
        encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
        thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
    ) -> Result<T, Error<E>> {
        let link = self.linked.derived(function, type_args)?;
        call_target_inner(
            Arc::clone(&self.linked),
            TARGET_EXPORT,
            link.id,
            None,
            Some(Arc::clone(&link.returns)),
            link.throws.clone(),
            options,
            encode,
            decode,
            thrown,
        )
        .await
    }

    /// Runs a call on the library's workers; the future resolves when the
    /// event thread sees the call finish. Dropping it cancels the call.
    #[doc(hidden)]
    pub async fn call<T, E>(
        &'static self,
        function: usize,
        options: super::CallOptions,
        encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
        thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
    ) -> Result<T, Error<E>> {
        let link = self.linked.function(function)?;
        let (id, returns, throws) = (link.id, Arc::clone(&link.returns), link.throws.clone());
        call_target_inner(
            Arc::clone(&self.linked),
            TARGET_EXPORT,
            id,
            None,
            Some(returns),
            throws,
            options,
            encode,
            decode,
            thrown,
        )
        .await
    }
}

/// Runs a call on the calling thread. Host calls BAML makes meanwhile come
/// back here and run on this thread (an async closure is driven to its end
/// here); the reply continues the call.
#[allow(clippy::too_many_arguments)]
pub(crate) fn call_target_sync<T, E>(
    linked: &Arc<Linked>,
    kind: u32,
    target: u64,
    pin: Option<Handle>,
    options: super::CallOptions,
    encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
    thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
) -> Result<T, Error<E>> {
    call_target_sync_inner(
        linked, kind, target, pin, None, options, encode, decode, thrown,
    )
}

#[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)]
fn call_target_sync_inner<T, E>(
    linked: &Arc<Linked>,
    kind: u32,
    target: u64,
    pin: Option<Handle>,
    throws: Option<&DescribedTy>,
    options: super::CallOptions,
    encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
    thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
) -> Result<T, Error<E>> {
    let shared = linked.shared()?;
    let cancel_tokens: Vec<Handle> = options.cancel_handles().to_vec();
    let cancel_check_fid = (!cancel_tokens.is_empty())
        .then_some(linked.cancel_token_is_cancelled)
        .flatten();
    let (kind, encode) = apply_options(linked, &options, kind, encode)?;
    let Some(timeout_ms) = deadline(options.timeout_ms_value())? else {
        return finish(linked, TIMED_OUT, &[], throws, decode, thrown);
    };
    let api = &shared.api;
    // Results and host-call arguments of this call can carry host values.
    let _window = Window::open();
    // The function value called stays pinned until the call ends.
    BUFFERS.with(|cell| {
        // A host call can make another sync call on this thread: use small
        // stack buffers so re-entrant calls avoid heap allocation too.
        let mut reentrant_args = EncodeBuf::new();
        let mut reentrant_out = [0u8; 1024];
        let mut borrowed = cell.try_borrow_mut();
        let (args, out): (&mut EncodeBuf, &mut [u8]) = match borrowed.as_deref_mut() {
            Ok(Buffers { args, out }) => (args, out.as_mut_slice()),
            Err(_) => (&mut reentrant_args, &mut reentrant_out[..]),
        };
        let sent = encode_args(args, linked, encode)?;
        if !sent.host_fns.is_empty() {
            if let Err(e) = shared.start_reader() {
                // Late host calls and drop notices need the event thread.
                sent.undo();
                return Err(Error::Sdk(e));
            }
        } else if !sent.tokens.is_empty() {
            // Host values only: their drop notices come as events, which
            // only the event thread reads. Where it cannot start (not
            // Unix), the call still runs and the values stay held.
            let _ = shared.start_reader();
        }
        let mut res = CallResult::default();
        // A callback still running at the call's deadline is given up (an
        // async one: a sync closure runs to its end on this thread).
        let give_up = (timeout_ms > 0)
            .then(|| std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms));
        // SAFETY: `args` and `out` are valid for their lengths during the call.
        let mut rc = unsafe {
            (api.call_sync)(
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
        if rc < 0 {
            sent.undo();
            let _ = shared.observe_generation();
            return Err(Error::Sdk(SdkError::new(format!(
                "baml_lib_call_sync returned {rc}"
            ))));
        }
        // The call got an id: the library keeps the arguments' handles
        // valid until it read them.
        drop(sent.pins);
        loop {
            let len = usize::try_from(res.len).unwrap_or(usize::MAX);
            let host_call = res.kind == EVENT_HOST_CALL;
            match rc {
                OK | HOST_CALL | TOO_SMALL => {}
                rc => {
                    return Err(Error::Sdk(SdkError::new(format!(
                        "baml_lib_call_sync returned {rc}"
                    ))));
                }
            }
            // The bytes: in `out`, or kept by the library (by the call id
            // for a result, by the reply id for host-call arguments).
            let big;
            let bytes: &[u8] = if rc == TOO_SMALL {
                let mut taken = vec![0u8; len];
                let mut got = 0usize;
                let key = if host_call { res.reply } else { res.call };
                // SAFETY: `taken` holds `len` writable bytes.
                let rc = unsafe { (api.take)(key, taken.as_mut_ptr(), len, &raw mut got) };
                if rc != OK {
                    return Err(Error::Sdk(SdkError::new(format!(
                        "baml_lib_take returned {rc}"
                    ))));
                }
                taken.truncate(got);
                big = taken;
                &big
            } else {
                &out[..len.min(out.len())]
            };
            if !host_call {
                let result = finish(linked, res.status, bytes, throws, decode, thrown);
                drop(pin);
                return result;
            }
            // Past the deadline or once any attached cancel token fires, drop
            // the callback future and answer with the Cancelled panic so the
            // library ends the call cleanly.
            let answer = super::host::block_on_cancellable(
                super::host::dispatch(res.host_fn, bytes, linked),
                give_up,
                cancel_check_fid.is_some(),
                || {
                    cancel_check_fid
                        .is_some_and(|fid| any_token_cancelled(shared, fid, &cancel_tokens))
                },
            )
            .unwrap_or_else(|| super::host::Reply::cancelled(linked));
            let (reply, host_fn) = (res.reply, res.host_fn);
            // SAFETY: the reply's bytes and `out` are valid for their
            // lengths during the call.
            rc = unsafe {
                (api.reply_sync)(
                    reply,
                    answer.status,
                    answer.bytes.as_ptr(),
                    answer.bytes.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &raw mut res,
                )
            };
            if rc < 0 || rc == UNKNOWN_REPLY || rc == WRONG_REPLY {
                answer.sent.undo();
                return Err(Error::Sdk(SdkError::new(format!(
                    "baml_lib_reply_sync returned {rc}"
                ))));
            }
            // Accepted: the library keeps the reply's handles valid itself.
            let _ = host_fn;
            drop(answer.sent.pins);
        }
    })
}

/// Checks whether any attached `baml.spawn.CancelToken` handle has fired by
/// calling the library's inline `baml.spawn.CancelToken.is_cancelled` export.
fn any_token_cancelled(shared: &Shared, is_cancelled_fid: u32, tokens: &[Handle]) -> bool {
    let mut out = [0u8; 16];
    for token in tokens {
        let mut arg = [0u8; 9];
        arg[0] = 1; // ARG_PRESENT
        arg[1..9].copy_from_slice(&token.id().to_le_bytes());
        let mut res = CallResult::default();
        // SAFETY: `arg` and `out` are valid stack buffers for the call.
        let rc = unsafe {
            (shared.api.call_sync)(
                TARGET_EXPORT,
                u64::from(is_cancelled_fid),
                arg.as_ptr(),
                arg.len(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut res,
            )
        };
        if rc == OK && res.status == RETURNED && res.len >= 1 && out[0] != 0 {
            return true;
        }
    }
    false
}

/// Encodes a call's arguments; on an error, gives back what the encoding
/// registered or counted.
fn encode_args(
    args: &mut EncodeBuf,
    linked: &Arc<Linked>,
    encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
) -> Result<super::host::Sent, ArgumentError> {
    let mut w = Writer::new(args, linked);
    let encoded = encode(&mut w);
    match (encoded, w.finish_sent()) {
        (Ok(()), Ok(sent)) => Ok(sent),
        (Err(e), Ok(sent) | Err((_, sent))) => {
            sent.undo();
            Err(e)
        }
        (Ok(()), Err((error, sent))) => {
            sent.undo();
            Err(ArgumentError {
                name: String::new(),
                error,
            })
        }
    }
}

/// Runs a call on the library's workers (see [`Library::call`]).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn call_target<T, E>(
    linked: Arc<Linked>,
    kind: u32,
    target: u64,
    pin: Option<Handle>,
    options: super::CallOptions,
    encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
    thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
) -> Result<T, Error<E>> {
    call_target_inner(
        linked, kind, target, pin, None, None, options, encode, decode, thrown,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn call_target_inner<T, E>(
    linked: Arc<Linked>,
    kind: u32,
    target: u64,
    pin: Option<Handle>,
    _returns: Option<Arc<DescribedTy>>,
    throws: Option<Arc<DescribedTy>>,
    options: super::CallOptions,
    encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
    thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
) -> Result<T, Error<E>> {
    let shared = linked.shared()?;
    let (kind, encode) = apply_options(&linked, &options, kind, encode)?;
    let Some(timeout_ms) = deadline(options.timeout_ms_value())? else {
        return finish(&linked, TIMED_OUT, &[], throws.as_deref(), decode, thrown);
    };
    let mut args = EncodeBuf::new();
    let sent = encode_args(&mut args, &linked, encode)?;
    if let Err(e) = shared.start_reader() {
        sent.undo();
        return Err(Error::Sdk(e));
    }
    // Released once the call has an id (the library keeps them valid);
    // the function value called stays pinned until the call ends.
    let pins = sent.pins;
    let target_pin = pin;
    let host = super::host::Sent {
        tokens: sent.tokens,
        host_fns: sent.host_fns,
        pins: Vec::new(),
    };
    let (status, bytes, window) = CallFuture {
        shared,
        drain: Drain {
            linked: Arc::clone(&linked),
        },
        kind,
        target,
        args,
        timeout_ms,
        call: None,
        sent: Some(host),
        pins,
        _target: target_pin,
        running: Vec::new(),
        future_handle: None,
    }
    .await?;
    let result = finish(&linked, status, &bytes, throws.as_deref(), decode, thrown);
    drop(window);
    result
}

/// Awaits a BAML `FutureRef` handle via `baml_lib_future_await` on the shared
/// event thread (same host-call and cancel-on-drop machinery as `CallFuture`).
pub(crate) async fn await_future_ref<T, E>(
    linked: Arc<Linked>,
    handle: Handle,
    timeout_ms: u64,
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
    thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
) -> Result<T, Error<E>> {
    let shared = linked.shared()?;
    shared.start_reader()?;
    let (status, bytes, window) = CallFuture {
        shared,
        drain: Drain {
            linked: Arc::clone(&linked),
        },
        kind: 0,
        target: handle.id(),
        args: EncodeBuf::new(),
        timeout_ms,
        call: None,
        sent: None,
        pins: Vec::new(),
        _target: Some(handle.clone()),
        running: Vec::new(),
        future_handle: Some(handle),
    }
    .await?;
    let result = finish(&linked, status, &bytes, None, decode, thrown);
    drop(window);
    result
}

fn finish<T, E>(
    linked: &Arc<Linked>,
    status: u32,
    bytes: &[u8],
    _throws: Option<&DescribedTy>,
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
    thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
) -> Result<T, Error<E>> {
    match status {
        RETURNED => {
            let mut r = Reader::new(bytes, linked);
            match decode(&mut r) {
                Ok(value) => {
                    if let Err(e) = r.finish() {
                        return Err(e.into());
                    }
                    Ok(value)
                }
                Err(e) => {
                    r.release_unadopted_ref_handle();
                    Err(e.into())
                }
            }
        }
        THREW => {
            // The bytes are read twice (the dynamic value, the typed
            // error): a handle in them gets one owner, shared by both.
            let handles = std::cell::RefCell::new(HashMap::new());
            let mut first = Reader::new(bytes, linked).with_handles(&handles);
            let (value, value_end, trace) = match decode_dynamic(&mut first) {
                Ok(v) => {
                    let end = first.position();
                    let trace = read_trace(&mut first);
                    (v, end, trace)
                }
                Err(e) => (
                    Value::String(format!("<undecodable: {e}>")),
                    bytes.len(),
                    Vec::new(),
                ),
            };
            let mut thrown_val = ThrownValue::new(value.clone());
            if let Value::RefHandle {
                ref handle,
                kind,
                type_id,
                ref realized_ty,
                ..
            } = value
            {
                thrown_val = thrown_val.with_ref_handle(
                    super::handles::ObjectHandle::from_parts(handle.clone(), Arc::clone(linked)),
                    kind,
                    type_id,
                    realized_ty.clone(),
                );
            }
            let value_bytes = &bytes[..value_end];
            let mut r = Reader::new(value_bytes, linked).with_handles(&handles);
            match thrown(&mut r) {
                Ok(Some(e)) if r.finish().is_ok() => Err(Error::Thrown {
                    value: Box::new(e),
                    trace,
                    thrown: thrown_val,
                }),
                // A thrown value of a type the library changed: never
                // a value of the SDK's type.
                Err(e @ DecodeError::TypeMismatch { .. }) => Err(Error::Decode(e)),
                _ => {
                    let message = runtime_error_message(linked, &value);
                    Err(Error::Runtime {
                        class_name: value.error_class_name(),
                        message,
                        trace,
                        thrown: thrown_val,
                    })
                }
            }
        }
        PANICKED => {
            let mut r = Reader::new(bytes, linked);
            let (value, value_end, trace) = match decode_dynamic(&mut r) {
                Ok(v) => {
                    let end = r.position();
                    let trace = read_trace(&mut r);
                    (v, end, trace)
                }
                Err(e) => (
                    Value::String(format!("<undecodable: {e}>")),
                    bytes.len(),
                    Vec::new(),
                ),
            };
            let message = value.message();
            Err(Error::Panic {
                class_name: value.error_class_name(),
                thrown: ThrownValue::panic(value, &message).with_bytes(&bytes[..value_end]),
                message,
                trace,
            })
        }
        EXITED => {
            let mut r = Reader::new(bytes, linked);
            let code = r.i64().unwrap_or(1);
            // Today's back end ends the process on `baml.sys.exit` too,
            // and maps a code outside i32 to 1 the same way.
            #[allow(clippy::exit)]
            std::process::exit(i32::try_from(code).unwrap_or(1))
        }
        // A cancel and a deadline are both today's Cancelled panic, with
        // today's message.
        CANCELLED | TIMED_OUT => Err(Error::Panic {
            class_name: Some(CANCELLED_CLASS.to_string()),
            message: CANCELLED_MESSAGE.to_string(),
            trace: Vec::new(),
            thrown: ThrownValue::panic(
                Value::Instance {
                    class: CANCELLED_CLASS.to_string(),
                    fields: vec![(
                        "message".to_string(),
                        Value::String(CANCELLED_MESSAGE.to_string()),
                    )],
                },
                CANCELLED_MESSAGE,
            ),
        }),
        REFUSED => Err(Error::Refused {
            message: String::from_utf8_lossy(bytes).into_owned(),
        }),
        other => Err(Error::Sdk(SdkError::new(format!(
            "unknown call status {other}"
        )))),
    }
}

fn read_trace(r: &mut Reader<'_>) -> Vec<String> {
    if r.remaining() < 4 {
        return Vec::new();
    }
    let Ok(n) = r.u32() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let Ok(line) = r.string() else {
            break;
        };
        out.push(line);
    }
    out
}

#[allow(dead_code)]
fn dynamic(linked: &Arc<Linked>, bytes: &[u8]) -> Value {
    let mut r = Reader::new(bytes, linked);
    decode_dynamic(&mut r).unwrap_or_else(|e| Value::String(format!("<undecodable: {e}>")))
}

/// The options block of a call (`BAML_LIB_TARGET_OPTIONS`): written in
/// front of the arguments when a cancel token is given, and the flag OR-ed
/// into the target kind. A library without `call_options` cannot take it.
#[allow(clippy::type_complexity)]
pub(crate) fn apply_options<'a>(
    linked: &Linked,
    options: &'a super::CallOptions,
    kind: u32,
    encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError> + 'a,
) -> Result<
    (
        u32,
        impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError> + 'a,
    ),
    SdkError,
> {
    let tokens = options.cancel_handles();
    let effective_kind = if tokens.is_empty() {
        kind
    } else {
        if !linked.call_options {
            return Err(SdkError::new(
                "the BAML library cannot take a cancel token with a call (its `describe` lists no \
                 `call_options` capability); repack it with a newer toolchain",
            ));
        }
        kind | TARGET_OPTIONS
    };
    Ok((effective_kind, move |w: &mut Writer<'_>| {
        if !tokens.is_empty() {
            w.u32(OPTION_CANCEL);
            w.count(tokens.len());
            for token in tokens {
                w.handle(token);
            }
        }
        encode(w)
    }))
}

/// The deadline a call's `timeout_ms` option gives the library (0: none),
/// checked as today's back end checks it: more than 2,147,483,647 ms is
/// refused before the call, and 0 (`None` here) times the call out before
/// it runs (the library reads 0 as "no deadline").
fn deadline(timeout_ms: Option<u32>) -> Result<Option<u64>, SdkError> {
    match timeout_ms {
        None => Ok(Some(0)),
        Some(0) => Ok(None),
        Some(t) if t > 2_147_483_647 => Err(SdkError::new("timeout_ms exceeds 2147483647")),
        Some(t) => Ok(Some(u64::from(t))),
    }
}

struct Buffers {
    args: EncodeBuf,
    out: Vec<u8>,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = RefCell::new(Buffers {
        args: EncodeBuf::new(),
        out: vec![0u8; 16 * 1024],
    });
}

/// The future of one async call. The call starts on the first poll. Host
/// calls of the call that arrive as events run here, in the caller's task:
/// their futures are polled with this future's waker, and their replies
/// go out from here. When the call ends, host calls still queued or
/// running belong to tasks the call spawned, which outlive it: each is
/// polled once more here, then answered on the host-call threads. When the
/// future is dropped before the call ends (a cancel), they are answered as
/// cancelled.
///
/// A future that is polled and then leaked (`mem::forget`) keeps its slot,
/// and so its result and waker, for the life of the process: forgetting it
/// is the only way to skip the cancel in `Drop`.
struct CallFuture {
    shared: &'static Shared,
    drain: Drain,
    kind: u32,
    target: u64,
    args: EncodeBuf,
    timeout_ms: u64,
    call: Option<u64>,
    /// Host values and host functions the arguments sent, until the call
    /// starts (given back when it does not).
    sent: Option<super::host::Sent>,
    /// Handles the arguments name, until the call has an id.
    pins: Vec<Handle>,
    /// The function value called, until the call ends.
    _target: Option<Handle>,
    /// Host calls being answered: (reply id, host function, the answer's
    /// future).
    running: Vec<(u64, u64, super::host::HostFuture)>,
    /// When `Some`, start via `baml_lib_future_await` instead of `baml_lib_call`.
    future_handle: Option<Handle>,
}

impl CallFuture {
    /// Starts the call, under the lock of the calls table, so the event
    /// thread cannot see an event of it before its slot exists.
    fn start(&mut self, cx: &Context<'_>) -> Result<(), SdkError> {
        let mut calls = self.shared.calls();
        if !calls.reader_running {
            let reason = calls
                .stopped
                .as_ref()
                .map_or("it is not running", |(_, reason)| reason.as_str());
            let error = SdkError::new(format!("the BAML library's event thread stopped: {reason}"));
            drop(calls);
            if let Some(sent) = self.sent.take() {
                sent.undo();
            }
            return Err(error);
        }
        let call = if let Some(ref future_handle) = self.future_handle {
            let mut out_call = 0u64;
            // SAFETY: valid out-pointer; `future_handle` is pinned in `self._target`.
            let rc = unsafe {
                (self.shared.api.future_await)(
                    future_handle.id(),
                    self.kind,
                    self.timeout_ms,
                    &raw mut out_call,
                )
            };
            if rc != OK || out_call == 0 {
                drop(calls);
                return Err(SdkError::new(format!(
                    "baml_lib_future_await failed ({rc})"
                )));
            }
            out_call
        } else {
            // SAFETY: `args` is valid for its length during the call.
            let call = unsafe {
                (self.shared.api.call)(
                    self.kind,
                    self.target,
                    self.args.as_ptr(),
                    self.args.len(),
                    self.timeout_ms,
                )
            };
            if call == 0 {
                drop(calls);
                if let Some(sent) = self.sent.take() {
                    sent.undo();
                }
                return Err(SdkError::new("the BAML library is not running"));
            }
            call
        };
        calls.slots.insert(
            call,
            Slot::Pending {
                waker: Some(cx.waker().clone()),
                host_calls: Vec::new(),
            },
        );
        drop(calls);
        self.sent = None;
        self.call = Some(call);
        self.args = EncodeBuf::new();
        self.pins.clear();
        Ok(())
    }

    /// The call ended with host calls of its spawned tasks still queued or
    /// running: each is dispatched or polled once more here, in the
    /// caller's task (so what a future binds to on its first poll, a
    /// runtime's timer, is the caller's), and those not done are answered
    /// on the host-call threads.
    fn hand_over(&mut self, queued: Vec<QueuedHostCall>, cx: &mut Context<'_>) {
        for host_call in queued {
            let future =
                super::host::dispatch(host_call.host_fn, &host_call.bytes, &self.drain.linked);
            drop(host_call.window);
            self.running
                .push((host_call.reply, host_call.host_fn, future));
        }
        if self.running.is_empty() {
            return;
        }
        self.poll_host_calls(cx);
        self.shared
            .orphan_all(Vec::new(), std::mem::take(&mut self.running));
    }

    /// Polls the host calls being answered; replies to those done.
    fn poll_host_calls(&mut self, cx: &mut Context<'_>) {
        let mut i = 0;
        while i < self.running.len() {
            if let Poll::Ready(answer) = self.running[i].2.as_mut().poll(cx) {
                let (reply, host_fn, _) = self.running.swap_remove(i);
                self.shared.send_reply(reply, host_fn, answer);
            } else {
                i += 1;
            }
        }
    }
}

impl Future for CallFuture {
    type Output = Result<(u32, Vec<u8>, Window), SdkError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let Some(call) = this.call else {
            return match this.start(cx) {
                Ok(()) => Poll::Pending,
                Err(e) => Poll::Ready(Err(e)),
            };
        };
        loop {
            let mut calls = this.shared.calls();
            let (queued, old_waker) = match calls.slots.get_mut(&call) {
                Some(Slot::Pending { waker, host_calls }) => {
                    // The waker replaced is dropped after the lock.
                    let old = match waker {
                        Some(w) if w.will_wake(cx.waker()) => None,
                        _ => waker.replace(cx.waker().clone()),
                    };
                    (std::mem::take(host_calls), old)
                }
                Some(Slot::Done(..) | Slot::Failed(_)) => {
                    let slot = calls.slots.remove(&call);
                    drop(calls);
                    this.call = None;
                    return match slot {
                        Some(Slot::Done(status, bytes, window, queued)) => {
                            if matches!(status, CANCELLED | TIMED_OUT) {
                                let linked = &this.drain.linked;
                                for q in queued {
                                    drop(q.window);
                                    this.shared.send_reply(
                                        q.reply,
                                        q.host_fn,
                                        super::host::Reply::cancelled(linked),
                                    );
                                }
                                for (reply, host_fn, future) in std::mem::take(&mut this.running) {
                                    drop(future);
                                    this.shared.send_reply(
                                        reply,
                                        host_fn,
                                        super::host::Reply::cancelled(linked),
                                    );
                                }
                            } else {
                                this.hand_over(queued, cx);
                            }
                            Poll::Ready(Ok((status, bytes, window)))
                        }
                        Some(Slot::Failed(reason)) => {
                            // The library is gone: nothing waits for these.
                            this.running.clear();
                            Poll::Ready(Err(SdkError::new(format!(
                                "the BAML library's event thread stopped: {reason}"
                            ))))
                        }
                        _ => unreachable!("matched a finished slot above"),
                    };
                }
                Some(Slot::Abandoned(_)) | None => {
                    drop(calls);
                    this.call = None;
                    return Poll::Ready(Err(SdkError::new("the call's result was lost")));
                }
            };
            drop(calls);
            drop(old_waker);
            let had = !queued.is_empty();
            for host_call in queued {
                let future =
                    super::host::dispatch(host_call.host_fn, &host_call.bytes, &this.drain.linked);
                drop(host_call.window);
                this.running
                    .push((host_call.reply, host_call.host_fn, future));
            }
            this.poll_host_calls(cx);
            // More host calls may have arrived (or the call finished) while
            // these ran: look again before waiting.
            if !had {
                return Poll::Pending;
            }
        }
    }
}

impl Drop for CallFuture {
    fn drop(&mut self) {
        if let Some(sent) = self.sent.take() {
            sent.undo();
        }
        let Some(call) = self.call else { return };
        let mut calls = self.shared.calls();
        match calls.slots.remove(&call) {
            Some(Slot::Pending { host_calls, .. }) => {
                // The result is read when it comes, only to release what it
                // holds.
                calls
                    .slots
                    .insert(call, Slot::Abandoned(self.drain.clone()));
                drop(calls);
                // SAFETY: plain call; an already finished call returns
                // BAML_LIB_UNKNOWN_CALL, which is fine.
                unsafe {
                    (self.shared.api.cancel)(call);
                }
                // The cancel ends their waits; should the call have ended
                // first, the answer reaches a task it left running.
                let linked = &self.drain.linked;
                for q in host_calls {
                    self.shared.send_reply(
                        q.reply,
                        q.host_fn,
                        super::host::Reply::cancelled(linked),
                    );
                }
                for (reply, host_fn, future) in std::mem::take(&mut self.running) {
                    drop(future);
                    self.shared
                        .send_reply(reply, host_fn, super::host::Reply::cancelled(linked));
                }
            }
            Some(Slot::Done(status, bytes, window, queued)) => {
                drop(calls);
                self.drain.run(status, &bytes);
                drop(window);
                // The call ended: its spawned tasks still wait for these.
                self.shared
                    .orphan_all(queued, std::mem::take(&mut self.running));
            }
            other => {
                drop(calls);
                drop(other);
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
    /// Optional fallback directory (such as the generated SDK's
    /// `CARGO_MANIFEST_DIR`) checked when the shared library is not next to
    /// the executable.
    fallback_dir: Option<&'static str>,
    /// The path `init_with_path` asked for, before anything loaded.
    requested: Mutex<Option<PathBuf>>,
    /// The loaded library and the path it came from. A failed load is not
    /// kept: the next call (or `init_with_path`) tries again.
    library: OnceLock<(&'static Library, PathBuf)>,
}

impl LibrarySlot {
    pub const fn new(program: &'static Program, stem: &'static str, env: &'static str) -> Self {
        Self {
            program,
            stem,
            env,
            fallback_dir: None,
            requested: Mutex::new(None),
            library: OnceLock::new(),
        }
    }

    /// Configures a fallback directory (typically `env!("CARGO_MANIFEST_DIR")`
    /// of the generated SDK crate) searched when the shared library is not
    /// found next to the running executable.
    #[must_use]
    pub const fn with_fallback_dir(mut self, dir: &'static str) -> Self {
        self.fallback_dir = Some(dir);
        self
    }

    fn requested(&self) -> std::sync::MutexGuard<'_, Option<PathBuf>> {
        self.requested
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The loaded library, loading it on first use.
    #[inline]
    pub fn get(&'static self) -> Result<&'static Library, SdkError> {
        match self.library.get() {
            Some((library, _)) => Ok(library),
            None => self.load(None, None),
        }
    }

    /// Loads (or tries again to load) the library, from `path` when given.
    /// Serialized by the `requested` lock, so two threads never load twice.
    fn load(
        &'static self,
        path: Option<&Path>,
        config: Option<InitConfig>,
    ) -> Result<&'static Library, SdkError> {
        let mut requested = self.requested();
        if let Some((library, loaded)) = self.library.get() {
            if let Some(path) = path
                && !same_file(path, loaded)
            {
                return Err(SdkError::new(format!(
                    "the BAML library is already loaded from {}; it cannot be replaced by {}",
                    loaded.display(),
                    path.display()
                )));
            }
            if config.as_ref().is_some_and(InitConfig::has_custom_config) {
                return Err(SdkError::new(
                    "the BAML library is already initialized; call init_with_config before any BAML call",
                ));
            }
            return Ok(library);
        }
        if let Some(path) = path {
            *requested = Some(path.to_path_buf());
        }
        let path = self.path_locked(requested.as_deref());
        let library: &'static Library = Box::leak(Box::new(match config {
            Some(cfg) => Library::load_with_config(&path, self.program, cfg)?,
            None => Library::load(&path, self.program)?,
        }));
        let _ = self.library.set((library, path));
        Ok(library)
    }

    /// Loads the library from `path`. Fails when a library is already loaded
    /// from another path; a failed earlier load is retried with this path.
    pub fn init_with_path(&'static self, path: &Path) -> Result<(), SdkError> {
        self.load(Some(path), None).map(|_| ())
    }

    /// Loads the library with custom runtime and sysop configuration
    /// (path, worker count, max calls, static env overrides, HTTP/env/raw
    /// sysop handlers, and capability policies).
    pub fn init_with_config(&'static self, mut config: InitConfig) -> Result<(), SdkError> {
        let path = config.path.take();
        self.load(path.as_deref(), Some(config)).map(|_| ())
    }

    /// Loads the library now. A function or type of the SDK that does not
    /// match the library does not make this fail: it fails on its own, with
    /// the reason, and [`Library::link_errors`] lists every such one.
    pub fn init(&'static self) -> Result<(), SdkError> {
        self.get().map(|_| ())
    }

    /// Runtime ABI metadata (`format`, `capabilities`, `interface_digest`, `handles`).
    pub fn abi_info(&'static self) -> Result<AbiInfo, SdkError> {
        Ok(self.get()?.abi_info())
    }

    /// Where the library is (or will be) loaded from: the loaded path; else
    /// the path given to [`init_with_path`](Self::init_with_path), the
    /// environment variable, or the library's file name next to the
    /// executable.
    pub fn path(&self) -> PathBuf {
        if let Some((_, loaded)) = self.library.get() {
            return loaded.clone();
        }
        let requested = self.requested();
        self.path_locked(requested.as_deref())
    }

    fn path_locked(&self, requested: Option<&Path>) -> PathBuf {
        if let Some(p) = requested {
            return p.to_path_buf();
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
        let exe_path = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .unwrap_or_default()
            .join(&file);
        if exe_path.is_file() {
            return exe_path;
        }
        if let Some(dir) = self.fallback_dir {
            let fallback = Path::new(dir).join(&file);
            if fallback.is_file() {
                return fallback;
            }
        }
        exe_path
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
}

fn runtime_error_message(linked: &Arc<Linked>, value: &Value) -> String {
    if let Value::RefHandle {
        handle,
        kind,
        type_id,
        ..
    } = value
    {
        let obj = super::handles::ObjectHandle::from_parts(handle.clone(), Arc::clone(linked));
        if *kind == super::handles::handle_kind::INSTANCE
            && *type_id != u32::MAX
            && let Some(def) = linked.described(*type_id)
            && let TypeKind::Class(fields) = &def.kind
            && let Some(idx) = fields.iter().position(|(name, _)| name == "message")
            && let Ok(idx) = u32::try_from(idx)
            && let Ok(msg) =
                obj.field_get_decoded(*type_id, idx, <String as super::codec::Decode>::decode)
        {
            return msg;
        }
    }
    value.message()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod drain_tests {
    use super::*;

    #[test]
    fn drain_decodes_flat_ref_handle_slot() {
        let doc = serde_json::json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0,
                    "kind": "opaque",
                    "name": "Tok",
                    "qualified_name": "Tok"
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &doc, None));
        let mut bytes = Vec::new();
        bytes.push(super::super::tag::REF_HANDLE);
        bytes.extend_from_slice(&99u64.to_le_bytes());
        bytes.push(super::super::handles::handle_kind::OBJECT);
        bytes.extend_from_slice(&0u32.to_le_bytes());

        let mut r = Reader::new(&bytes, &linked);
        let decoded = decode_dynamic(&mut r).unwrap();
        assert!(matches!(
            decoded,
            Value::RefHandle {
                kind: super::super::handles::handle_kind::OBJECT,
                type_id: 0,
                ..
            }
        ));
        r.finish().unwrap();

        let drain = Drain { linked };
        drain.run(THREW, &bytes);
    }

    #[test]
    fn bridge3_v7_constants_match_c_header() {
        assert_eq!(FORMAT, 7);
        assert_eq!(UNKNOWN_HANDLE, 5);
        assert_eq!(ERR_TYPE_MISMATCH, -5);
        assert_eq!(ERR_INDEX_OUT_OF_BOUNDS, -6);
        assert_eq!(ERR_KEY_NOT_FOUND, -7);
        assert_eq!(ERR_INVALID_OPERATION, -9);
        assert_eq!(ERR_FIELD_NOT_FOUND, -10);
        assert_eq!(super::super::tag::REF_HANDLE, 10);
        assert_eq!(super::super::handles::handle_kind::FUNCTION, 0);
        assert_eq!(super::super::handles::handle_kind::FUTURE, 1);
        assert_eq!(super::super::handles::handle_kind::OBJECT, 2);
        assert_eq!(super::super::handles::handle_kind::INSTANCE, 3);
        assert_eq!(super::super::handles::handle_kind::LIST, 4);
        assert_eq!(super::super::handles::handle_kind::MAP, 5);
        assert_eq!(super::super::handles::handle_kind::TUPLE, 6);
    }

    #[test]
    fn config_abi_layout_matches_c_header() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<Config>(), 40);
        assert_eq!(std::mem::offset_of!(Config, size), 0);
        assert_eq!(std::mem::offset_of!(Config, workers), 4);
        assert_eq!(std::mem::offset_of!(Config, max_calls), 8);
        assert_eq!(std::mem::offset_of!(Config, sysop_flags), 12);
        assert_eq!(std::mem::offset_of!(Config, sysop_policy_mask), 16);
        assert_eq!(std::mem::offset_of!(Config, env_overrides), 24);
    }

    #[test]
    fn runtime_error_message_releases_non_string_ref_handle_field() {
        static RELEASED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

        unsafe extern "C" fn mock_field_get_ref_handle(
            _handle: u64,
            _expected_type_id: u32,
            _field_idx: u32,
            out: *mut u8,
            cap: usize,
            len: *mut usize,
            _take_id: *mut u64,
        ) -> i32 {
            let mut slot = Vec::with_capacity(14);
            slot.push(super::super::tag::REF_HANDLE);
            slot.extend_from_slice(&777u64.to_le_bytes());
            slot.push(super::super::handles::handle_kind::LIST);
            slot.extend_from_slice(&u32::MAX.to_le_bytes());
            assert!(slot.len() <= cap);
            unsafe {
                std::ptr::copy_nonoverlapping(slot.as_ptr(), out, slot.len());
                *len = slot.len();
            }
            OK
        }

        unsafe extern "C" fn mock_release(id: u64) -> i32 {
            lock(&RELEASED).push(id);
            OK
        }

        let doc = serde_json::json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0,
                    "kind": "class",
                    "name": "BadErr",
                    "qualified_name": "BadErr",
                    "fields": [
                        {"name": "message", "type": {"kind": "list", "of": {"kind": "int"}}}
                    ]
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &doc, None));
        linked.set_test_field_get_hooks_for_tests(
            Some(mock_field_get_ref_handle),
            Some(mock_release),
        );
        lock(&RELEASED).clear();

        let err_val = Value::RefHandle {
            handle: Handle::new(42, 0, None),
            kind: super::super::handles::handle_kind::INSTANCE,
            type_id: 0,
            class: Some("BadErr".to_string()),
            realized_ty: None,
        };
        let msg = runtime_error_message(&linked, &err_val);
        assert_eq!(msg, "<user.BadErr>");
        assert_eq!(*lock(&RELEASED), vec![777]);
    }

    #[test]
    fn runtime_error_message_reads_string_field_without_releasing() {
        static RELEASED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

        unsafe extern "C" fn mock_field_get_string(
            _handle: u64,
            _expected_type_id: u32,
            _field_idx: u32,
            out: *mut u8,
            cap: usize,
            len: *mut usize,
            _take_id: *mut u64,
        ) -> i32 {
            let text = b"something broke";
            let mut slot = Vec::with_capacity(1 + 4 + text.len());
            slot.push(super::super::tag::STRING);
            slot.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
            slot.extend_from_slice(text);
            assert!(slot.len() <= cap);
            unsafe {
                std::ptr::copy_nonoverlapping(slot.as_ptr(), out, slot.len());
                *len = slot.len();
            }
            OK
        }

        unsafe extern "C" fn mock_release(id: u64) -> i32 {
            lock(&RELEASED).push(id);
            OK
        }

        let doc = serde_json::json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0,
                    "kind": "class",
                    "name": "StrErr",
                    "qualified_name": "StrErr",
                    "fields": [
                        {"name": "message", "type": {"kind": "string"}}
                    ]
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &doc, None));
        linked.set_test_field_get_hooks_for_tests(Some(mock_field_get_string), Some(mock_release));
        lock(&RELEASED).clear();

        let err_val = Value::RefHandle {
            handle: Handle::new(43, 0, None),
            kind: super::super::handles::handle_kind::INSTANCE,
            type_id: 0,
            class: Some("StrErr".to_string()),
            realized_ty: None,
        };
        let msg = runtime_error_message(&linked, &err_val);
        assert_eq!(msg, "something broke");
        assert!(lock(&RELEASED).is_empty());
    }
}
