//! Bridge3 live handle types (`ObjectHandle`, `ListRef`, `MapRef`, `BytesRef`,
//! `StringRef`, `BigIntRef`, `TupleRef`, `FutureRef`, `WeakRef`) and
//! Format v6 mixed-mode encoding / ref-mode decoding traits.
//!
//! Every handle wraps [`Handle`] (`Arc<HandleInner>`), making cloning
//! zero-FFI and infallible, equality/hashing immutable and sound (keyed on
//! `(load, id)`), and release strictly `Drop`-driven (single `baml_lib_release`
//! when the last clone drops).

#![allow(unsafe_code)]

use std::{
    collections::{BTreeMap, HashMap},
    convert::Infallible,
    fmt,
    future::{Future, IntoFuture},
    hash::{Hash, Hasher},
    marker::PhantomData,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use indexmap::IndexMap;
use num_bigint::{BigInt, Sign};

use super::{
    BamlFunction, CallOptions, DecodeError, Error, Handle, HandleError, HostValue, Map, Reader,
    Value, Writer,
    codec::{Decode, EncodeDynamic, FromDynamic},
    library::{HandleWeakReleaseFn, Linked, TARGET_CALLABLE, TARGET_RETURN_HANDLE},
    tag,
    wire::EncodeBuf,
};

/// C ABI handle kind codes (`BAML_LIB_HANDLE_KIND_*` in `baml_lib.h`).
pub mod handle_kind {
    pub const FUNCTION: u8 = 0;
    pub const FUTURE: u8 = 1;
    pub const OBJECT: u8 = 2;
    pub const INSTANCE: u8 = 3;
    pub const LIST: u8 = 4;
    pub const MAP: u8 = 5;
    pub const BYTES: u8 = 6;
    pub const STRING: u8 = 7;
    pub const BIGINT: u8 = 8;
    pub const TUPLE: u8 = 9;
}

const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
const SMALL_BUF: usize = 4096;

/// Shared core handle carrying a live [`Handle`] plus the [`Linked`] runtime
/// tables of the SDK instance that owns it (strictly per-SDK-instance).
#[derive(Clone)]
pub struct ObjectHandle {
    handle: Handle,
    linked: Arc<Linked>,
}

impl ObjectHandle {
    /// Creates an `ObjectHandle` from an already-owned [`Handle`] and its [`Linked`].
    #[doc(hidden)]
    pub fn from_parts(handle: Handle, linked: Arc<Linked>) -> Self {
        Self { handle, linked }
    }

    /// Creates a new `ObjectHandle` from a freshly issued C ABI handle ID.
    pub(crate) fn from_raw(id: u64, linked: Arc<Linked>) -> Self {
        let handle = Handle::new(id, linked.load_id(), linked.release_fn());
        Self { handle, linked }
    }

    /// The underlying [`Handle`].
    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    /// The numeric handle ID.
    pub fn id(&self) -> u64 {
        self.handle.id()
    }

    /// The owning SDK's linked runtime tables.
    #[doc(hidden)]
    pub fn linked(&self) -> &Arc<Linked> {
        &self.linked
    }

    /// Allocates a new BAML class instance by `type_id` using `baml_lib_alloc`.
    #[doc(hidden)]
    pub fn alloc(
        linked: &Arc<Linked>,
        type_id: u32,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, linked, encode_body)?;
        linked.ensure_reader_for_sent(&sent)?;
        let mut out_handle = 0u64;
        // SAFETY: `buf` is valid for its length and `out_handle` is a valid out-pointer.
        let rc = unsafe { (api.alloc)(type_id, buf.as_ptr(), buf.len(), &raw mut out_handle) };
        if rc != OK {
            sent.undo();
            return Err(linked.map_handle_error(rc, 0));
        }
        drop(sent.pins);
        Ok(Self::from_raw(out_handle, Arc::clone(linked)))
    }

    /// Allocates a non-immediate BAML object described by `type_json` via `baml_lib_alloc_typed`.
    #[doc(hidden)]
    pub fn alloc_typed(
        linked: &Arc<Linked>,
        type_json: &str,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, linked, encode_body)?;
        linked.ensure_reader_for_sent(&sent)?;
        let mut out_handle = 0u64;
        // SAFETY: valid buffers and out-pointer.
        let rc = unsafe {
            (api.alloc_typed)(
                type_json.as_ptr(),
                type_json.len(),
                buf.as_ptr(),
                buf.len(),
                &raw mut out_handle,
            )
        };
        if rc != OK {
            sent.undo();
            return Err(linked.map_handle_error(rc, 0));
        }
        drop(sent.pins);
        Ok(Self::from_raw(out_handle, Arc::clone(linked)))
    }

    /// Increments the C ABI refcount on this handle via `baml_lib_handle_retain`
    /// and returns an independently owned `ObjectHandle` sharing the same ID.
    pub fn retain(&self) -> Result<Self, HandleError> {
        let api = self.linked.api()?;
        // SAFETY: plain C ABI call.
        let rc = unsafe { (api.handle_retain)(self.id()) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(Self::from_raw(self.id(), Arc::clone(&self.linked)))
    }

    /// Returns the runtime handle kind (`handle_kind::*`).
    pub fn kind(&self) -> Result<u8, HandleError> {
        let api = self.linked.api()?;
        let mut out = 0u8;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.handle_kind)(self.id(), &raw mut out) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(out)
    }

    /// Returns the library `type_id` of a named object, or `None` for anonymous containers/primitives.
    pub fn type_id(&self) -> Result<Option<u32>, HandleError> {
        let api = self.linked.api()?;
        let mut out = u32::MAX;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.handle_type_id)(self.id(), &raw mut out) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok((out != u32::MAX).then_some(out))
    }

    /// Checks whether two handles refer to the exact same object on `bex2_heap`.
    pub fn same(&self, other: &Self) -> Result<bool, HandleError> {
        let api = self.linked.api()?;
        let mut out = 0u8;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.handle_same)(self.id(), other.id(), &raw mut out) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(out != 0)
    }

    /// Cycle-safe human-readable representation via `baml_lib_repr`.
    pub fn repr(&self) -> Result<String, HandleError> {
        let api = self.linked.api()?;
        let bytes = run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| {
            // SAFETY: valid buffers and out-pointers.
            unsafe { (api.repr)(self.id(), out, cap, len, take_id) }
        })?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Creates a non-rooting weak handle via `baml_lib_handle_downgrade`.
    pub fn downgrade(&self) -> Result<WeakHandle, HandleError> {
        let api = self.linked.api()?;
        let mut weak_id = 0u64;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.handle_downgrade)(self.id(), &raw mut weak_id) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(WeakHandle::new(weak_id, Arc::clone(&self.linked)))
    }

    /// Captures the self-describing snapshot bytes of this live object via `baml_lib_snapshot`.
    #[doc(hidden)]
    pub fn snapshot_bytes(&self) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| {
            // SAFETY: valid buffers and out-pointers.
            unsafe { (api.snapshot)(self.id(), out, cap, len, take_id) }
        })
    }

    /// Reads field `field_idx` of a class instance (verifying `expected_type_id`).
    #[doc(hidden)]
    pub fn field_get_bytes(
        &self,
        expected_type_id: u32,
        field_idx: u32,
    ) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| {
            // SAFETY: valid buffers and out-pointers.
            unsafe {
                (api.field_get)(
                    self.id(),
                    expected_type_id,
                    field_idx,
                    out,
                    cap,
                    len,
                    take_id,
                )
            }
        })
    }

    /// Sets field `field_idx` of a class instance (verifying `expected_type_id`) using mixed-mode bytes.
    #[doc(hidden)]
    pub fn field_set(
        &self,
        expected_type_id: u32,
        field_idx: u32,
        encode: impl FnOnce(&mut Writer<'_>),
    ) -> Result<(), HandleError> {
        let api = self.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.linked, encode)?;
        self.linked.ensure_reader_for_sent(&sent)?;
        // SAFETY: `buf` is valid for its length.
        let rc = unsafe {
            (api.field_set)(
                self.id(),
                expected_type_id,
                field_idx,
                buf.as_ptr(),
                buf.len(),
            )
        };
        if rc != OK {
            sent.undo();
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    /// Reads field `field_name` dynamically on the runtime class of this instance.
    #[doc(hidden)]
    pub fn field_get_by_name_bytes(&self, field_name: &str) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        let nb = field_name.as_bytes();
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| {
            // SAFETY: valid name slice, buffers, and out-pointers.
            unsafe {
                (api.field_get_by_name)(self.id(), nb.as_ptr(), nb.len(), out, cap, len, take_id)
            }
        })
    }

    /// Sets field `field_name` dynamically on the runtime class of this instance.
    #[doc(hidden)]
    pub fn field_set_by_name(
        &self,
        field_name: &str,
        encode: impl FnOnce(&mut Writer<'_>),
    ) -> Result<(), HandleError> {
        let api = self.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.linked, encode)?;
        self.linked.ensure_reader_for_sent(&sent)?;
        let nb = field_name.as_bytes();
        // SAFETY: `nb` and `buf` are valid for their lengths.
        let rc = unsafe {
            (api.field_set_by_name)(self.id(), nb.as_ptr(), nb.len(), buf.as_ptr(), buf.len())
        };
        if rc != OK {
            sent.undo();
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    /// Dynamically dispatches an interface instance method on this handle (sync).
    #[doc(hidden)]
    pub fn call_iface_method_sync<R: DecodeRef>(
        &self,
        iface_qn: &str,
        method: &str,
        encode_extra_args: impl FnOnce(&mut Writer<'_>),
    ) -> Result<R, Error> {
        let tid = self.type_id()?.ok_or_else(|| {
            Error::Sdk(super::error::SdkError::new(format!(
                "interface handle has no runtime class type id for `{iface_qn}.{method}`"
            )))
        })?;
        let fid = self
            .linked
            .iface_method_id(iface_qn, tid, method)
            .ok_or_else(|| {
                Error::Sdk(super::error::SdkError::new(format!(
                    "interface method `{iface_qn}.{method}` not exported for runtime type id {tid}"
                )))
            })?;
        self.linked.call_export_ref_sync(
            fid,
            |w| {
                w.arg_handle(self.handle());
                encode_extra_args(w);
                Ok(())
            },
            |r| {
                let v = R::decode_ref(r)?;
                r.finish()?;
                Ok(v)
            },
        )
    }

    /// Dynamically dispatches an interface instance method on this handle (async).
    #[doc(hidden)]
    pub async fn call_iface_method_async<R: DecodeRef>(
        &self,
        iface_qn: &str,
        method: &str,
        encode_extra_args: impl FnOnce(&mut Writer<'_>),
    ) -> Result<R, Error> {
        let tid = self.type_id()?.ok_or_else(|| {
            Error::Sdk(super::error::SdkError::new(format!(
                "interface handle has no runtime class type id for `{iface_qn}.{method}`"
            )))
        })?;
        let fid = self
            .linked
            .iface_method_id(iface_qn, tid, method)
            .ok_or_else(|| {
                Error::Sdk(super::error::SdkError::new(format!(
                    "interface method `{iface_qn}.{method}` not exported for runtime type id {tid}"
                )))
            })?;
        Arc::clone(&self.linked)
            .call_export_ref_async(
                fid,
                |w| {
                    w.arg_handle(self.handle());
                    encode_extra_args(w);
                    Ok(())
                },
                |r| {
                    let v = R::decode_ref(r)?;
                    r.finish()?;
                    Ok(v)
                },
            )
            .await
    }

    /// Decodes a self-describing snapshot as a typed Rust value `V: Decode`
    /// (for classes, reads `tag::INSTANCE` + `type_id` then `V::decode`).
    #[doc(hidden)]
    pub fn decode_snapshot_class<V: Decode>(&self, expected_sdk_type: usize) -> Result<V, Error> {
        let bytes = self.snapshot_bytes()?;
        let mut r = Reader::new(&bytes, &self.linked);
        let t = r.u8()?;
        if t != tag::INSTANCE {
            return Err(Error::Decode(DecodeError::WrongType {
                expected: "a class instance snapshot",
                got: "another tag",
            }));
        }
        let id = r.u32()?;
        if !self.linked.is_type(id, expected_sdk_type)? {
            return Err(Error::Decode(DecodeError::FqnMismatch {
                expected: self.linked.type_name(expected_sdk_type),
                got: self
                    .linked
                    .described(id)
                    .map_or_else(|| format!("#{id}"), |d| d.qualified.clone()),
            }));
        }
        let val = V::decode(&mut r)?;
        r.finish()?;
        Ok(val)
    }
}

impl PartialEq for ObjectHandle {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle
    }
}

impl Eq for ObjectHandle {}

impl Hash for ObjectHandle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.handle.hash(state);
    }
}

impl fmt::Debug for ObjectHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.repr() {
            Ok(s) => f.write_str(&s),
            Err(_) => write!(f, "ObjectHandle({})", self.id()),
        }
    }
}

// ───────────── WeakHandle / WeakRef ─────────────

struct WeakHandleInner {
    id: u64,
    linked: Arc<Linked>,
    weak_release: Option<HandleWeakReleaseFn>,
}

impl Drop for WeakHandleInner {
    fn drop(&mut self) {
        if let Some(release) = self.weak_release {
            // SAFETY: lock-only weak release; safe after shutdown.
            unsafe {
                release(self.id);
            }
        }
    }
}

/// Non-rooting weak handle to a BAML object on `bex2_heap`.
#[derive(Clone)]
pub struct WeakHandle(Arc<WeakHandleInner>);

impl WeakHandle {
    fn new(id: u64, linked: Arc<Linked>) -> Self {
        let weak_release = linked.weak_release_fn();
        Self(Arc::new(WeakHandleInner {
            id,
            linked,
            weak_release,
        }))
    }

    /// Numeric weak handle ID.
    pub fn id(&self) -> u64 {
        self.0.id
    }

    /// Upgrades to a strong [`ObjectHandle`], or returns `Ok(None)` if the target was collected.
    pub fn upgrade(&self) -> Result<Option<ObjectHandle>, HandleError> {
        const EMPTY: i32 = 2;
        let api = self.0.linked.api()?;
        let mut out_id = 0u64;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.handle_upgrade)(self.0.id, &raw mut out_id) };
        if rc == EMPTY || (rc == OK && out_id == 0) {
            return Ok(None);
        }
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id));
        }
        Ok(Some(ObjectHandle::from_raw(
            out_id,
            Arc::clone(&self.0.linked),
        )))
    }
}

/// Typed weak reference to a Bridge3 handle `T`.
pub struct WeakRef<T: RefObject> {
    inner: WeakHandle,
    _marker: PhantomData<fn() -> T>,
}

impl<T: RefObject> Clone for WeakRef<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T: RefObject> fmt::Debug for WeakRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WeakRef({})", self.inner.id())
    }
}

impl<T: RefObject> WeakRef<T> {
    pub(crate) fn new(inner: WeakHandle) -> Self {
        Self {
            inner,
            _marker: PhantomData,
        }
    }

    /// Upgrades this weak reference to a strong `T`, returning `Ok(None)` if
    /// the object has already been garbage-collected.
    pub fn upgrade(&self) -> Result<Option<T>, Error> {
        match self.inner.upgrade()? {
            Some(handle) => Ok(Some(T::from_object_handle(handle)?)),
            None => Ok(None),
        }
    }
}

// ───────────── Core Bridge3 Traits ─────────────

/// Implemented by every Bridge3 live handle type (`FooRef`, `ListRef<T>`,
/// `MapRef<K, V>`, `BytesRef`, `StringRef`, `BigIntRef`, `TupleRef<...>`,
/// `FutureRef<...>`, and ref-bearing unions).
pub trait RefObject: Sized + Clone + PartialEq + Eq + Hash {
    /// Underlying [`ObjectHandle`].
    fn object_handle(&self) -> &ObjectHandle;

    /// Wraps an [`ObjectHandle`] into `Self`.
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError>;

    /// Expected `BAML_LIB_HANDLE_KIND_*` byte.
    fn expected_handle_kind() -> u8;

    /// Expected qualified type name (for named class instances).
    fn expected_type_name() -> Option<&'static str> {
        None
    }

    /// Creates a non-rooting [`WeakRef`] to this object.
    fn downgrade(&self) -> Result<WeakRef<Self>, HandleError> {
        Ok(WeakRef::new(self.object_handle().downgrade()?))
    }

    /// Cycle-safe debug representation from `baml_lib_repr`.
    fn repr(&self) -> Result<String, HandleError> {
        self.object_handle().repr()
    }
}

/// Associates a Bridge3 `Ref(T)` type with its eager snapshot Rust value type `V`.
/// Produces the `baml_lib_describe`-compatible JSON type descriptor for a Rust
/// Bridge3 ref or primitive type, used by generic handle constructors (`BoxRef<T>::new`
/// via `baml_lib_alloc_typed`).
pub trait BamlTypeDesc {
    #[doc(hidden)]
    fn baml_type_desc(linked: &Arc<Linked>) -> Result<String, Error>;
}

impl BamlTypeDesc for i64 {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"int"}"#.to_string())
    }
}
impl BamlTypeDesc for f64 {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"float"}"#.to_string())
    }
}
impl BamlTypeDesc for bool {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"bool"}"#.to_string())
    }
}
impl BamlTypeDesc for () {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"null"}"#.to_string())
    }
}
impl BamlTypeDesc for String {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"string"}"#.to_string())
    }
}
impl BamlTypeDesc for StringRef {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"string"}"#.to_string())
    }
}
impl BamlTypeDesc for Vec<u8> {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"bytes"}"#.to_string())
    }
}
impl BamlTypeDesc for BytesRef {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"bytes"}"#.to_string())
    }
}
impl BamlTypeDesc for BigInt {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"bigint"}"#.to_string())
    }
}
impl BamlTypeDesc for BigIntRef {
    fn baml_type_desc(_: &Arc<Linked>) -> Result<String, Error> {
        Ok(r#"{"kind":"bigint"}"#.to_string())
    }
}
impl<T: BamlTypeDesc> BamlTypeDesc for Option<T> {
    fn baml_type_desc(linked: &Arc<Linked>) -> Result<String, Error> {
        Ok(format!(
            r#"{{"kind":"optional","of":{}}}"#,
            T::baml_type_desc(linked)?
        ))
    }
}
impl<T: BamlTypeDesc> BamlTypeDesc for ListRef<T> {
    fn baml_type_desc(linked: &Arc<Linked>) -> Result<String, Error> {
        Ok(format!(
            r#"{{"kind":"list","of":{}}}"#,
            T::baml_type_desc(linked)?
        ))
    }
}
impl<K: BamlTypeDesc, V: BamlTypeDesc> BamlTypeDesc for MapRef<K, V> {
    fn baml_type_desc(linked: &Arc<Linked>) -> Result<String, Error> {
        Ok(format!(
            r#"{{"kind":"map","key":{},"value":{}}}"#,
            K::baml_type_desc(linked)?,
            V::baml_type_desc(linked)?
        ))
    }
}

/// Checked downcast from a dynamic [`ObjectHandle`] (e.g. an interface handle)
/// to a concrete generated `*Ref` handle type.
pub trait FromObjectHandle: Sized {
    #[doc(hidden)]
    fn from_object_handle_checked(handle: &ObjectHandle) -> Result<Option<Self>, Error>;
}

pub trait SnapshotType {
    type Value;

    /// Decodes a self-describing snapshot stream (from `baml_lib_snapshot`) into `Self::Value`.
    #[doc(hidden)]
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Self::Value, DecodeError>;
}

/// Decodes a value from Format v6 ref-mode streams (`TARGET_RETURN_HANDLE` typed
/// responses and `field_get`/`list_get`/`map_get` self-describing `ref_value_held`
/// responses).
pub trait DecodeRef: Sized {
    /// Decodes from a typed ref-mode stream (`result_ref_held`).
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError>;

    /// Decodes from a self-describing ref-mode stream (`ref_value_held`, where
    /// handle-bearing objects carry `tag::REF_HANDLE (19)` + `u64 id` + `u8 kind` + `u32 type_id`).
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
}

/// Encodes a value into Format v6 mixed-mode streams (`VALUE_INLINE` / `VALUE_HANDLE`
/// prefixes before handle-bearing types; immediates inline).
pub trait EncodeMixed {
    /// Writes the value in mixed mode (for `field_set`, `list_push`, `map_set`,
    /// nested fields inside `ARG_MIXED` / `baml_lib_alloc`).
    fn encode_mixed(&self, w: &mut Writer<'_>);

    /// Writes the value as a top-level argument to `baml_lib_call` / `call_sync`.
    /// Defaults to `ARG_MIXED` + `encode_mixed`; handle types override with `ARG_HANDLE`.
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_mixed();
        self.encode_mixed(w);
    }
}

/// Helper: decodes a `tag::REF_HANDLE` prefix and verifies `expected_kind`
/// before adopting handle ownership.
pub fn read_ref_handle_dynamic(
    r: &mut Reader<'_>,
    expected_kind: u8,
) -> Result<(ObjectHandle, u32), DecodeError> {
    let t = r.u8()?;
    if t != tag::REF_HANDLE {
        return Err(DecodeError::WrongType {
            expected: "a ref handle",
            got: "another tag",
        });
    }
    let id_pos = r.position();
    let id = r.u64()?;
    let kind = r.u8()?;
    let type_id = r.u32()?;
    if kind != expected_kind {
        return Err(DecodeError::WrongType {
            expected: "matching handle kind",
            got: "another handle kind",
        });
    }
    let handle = r.adopt_handle(id_pos, id)?;
    Ok((ObjectHandle::from_parts(handle, r.linked_arc()), type_id))
}

/// Helper: decodes a `tag::REF_HANDLE` for a specific class instance, checking
/// both `handle_kind::INSTANCE` and `r.is_type(type_id, expected_sdk_type)`
/// BEFORE adopting handle ownership so failed union trials never release it.
pub fn read_ref_instance_dynamic(
    r: &mut Reader<'_>,
    expected_sdk_type: usize,
    expected_qualified: &'static str,
) -> Result<ObjectHandle, DecodeError> {
    let t = r.u8()?;
    if t != tag::REF_HANDLE {
        return Err(DecodeError::WrongType {
            expected: expected_qualified,
            got: "another tag",
        });
    }
    let id_pos = r.position();
    let id = r.u64()?;
    let kind = r.u8()?;
    let type_id = r.u32()?;
    if kind != handle_kind::INSTANCE {
        return Err(DecodeError::WrongType {
            expected: expected_qualified,
            got: "another handle kind",
        });
    }
    if !r.is_type(type_id, expected_sdk_type)? {
        return Err(DecodeError::FqnMismatch {
            expected: expected_qualified,
            got: r.type_name(type_id).unwrap_or("?").to_string(),
        });
    }
    let handle = r.adopt_handle(id_pos, id)?;
    Ok(ObjectHandle::from_parts(handle, r.linked_arc()))
}

/// Trial helper: peeks a `tag::REF_HANDLE` of `expected_kind` without adopting
/// handle ownership on mismatch.
fn try_read_ref_handle_dynamic(
    r: &mut Reader<'_>,
    expected_kind: u8,
) -> Result<Option<ObjectHandle>, DecodeError> {
    let pos = r.position();
    if r.u8()? == tag::REF_HANDLE {
        let id_pos = r.position();
        let id = r.u64()?;
        let kind = r.u8()?;
        let _type_id = r.u32()?;
        if kind == expected_kind {
            let handle = r.adopt_handle(id_pos, id)?;
            return Ok(Some(ObjectHandle::from_parts(handle, r.linked_arc())));
        }
    }
    r.seek(pos);
    Ok(None)
}

/// Helper: writes a `tag::REF_HANDLE` dynamic value for callbacks / `FnRef` args.
pub fn write_ref_handle_dynamic(handle: &ObjectHandle, kind: u8, type_id: u32, w: &mut Writer<'_>) {
    w.u8(tag::REF_HANDLE);
    w.handle(handle.handle());
    w.u8(kind);
    w.u32(type_id);
}

// ───────────── Staged output & encoding helpers ─────────────

fn encode_for_handle_op(
    buf: &mut EncodeBuf,
    linked: &Arc<Linked>,
    encode: impl FnOnce(&mut Writer<'_>),
) -> Result<super::host::Sent, HandleError> {
    let mut w = Writer::new(buf, linked);
    encode(&mut w);
    match w.finish_sent() {
        Ok(sent) => Ok(sent),
        Err((err, sent)) => {
            sent.undo();
            Err(HandleError::InvalidOperation {
                message: err.to_string(),
            })
        }
    }
}

/// Runs a variable-size C ABI handle op using Option A1 atomic staging:
/// copies directly from the stack buffer on `OK`, or fetches staged bytes via
/// `baml_lib_take(take_id, ...)` on `TOO_SMALL`.
fn run_staged_op(
    linked: &Arc<Linked>,
    handle_id: u64,
    call: impl FnOnce(*mut u8, usize, *mut usize, *mut u64) -> i32,
) -> Result<Vec<u8>, HandleError> {
    let mut buf = [0u8; SMALL_BUF];
    let mut len = 0usize;
    let mut take_id = 0u64;
    let rc = call(buf.as_mut_ptr(), buf.len(), &raw mut len, &raw mut take_id);
    match rc {
        OK => Ok(buf[..len.min(buf.len())].to_vec()),
        TOO_SMALL => linked.take_staged(take_id, len),
        other => Err(linked.map_handle_error(other, handle_id)),
    }
}

// ───────────── Primitive Implementations ─────────────

impl SnapshotType for i64 {
    type Value = i64;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<i64, DecodeError> {
        match r.u8()? {
            tag::INT => r.i64(),
            _ => Err(DecodeError::WrongType {
                expected: "int",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for i64 {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.i64()
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::INT => r.i64(),
            _ => Err(DecodeError::WrongType {
                expected: "int",
                got: "another tag",
            }),
        }
    }
}

impl EncodeMixed for i64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.i64(*self);
    }
}

impl EncodeMixed for &i64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.i64(**self);
    }
}

impl SnapshotType for f64 {
    type Value = f64;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<f64, DecodeError> {
        match r.u8()? {
            tag::FLOAT => r.f64(),
            #[allow(clippy::cast_precision_loss)]
            tag::INT => Ok(r.i64()? as f64),
            _ => Err(DecodeError::WrongType {
                expected: "float",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for f64 {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.f64()
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::FLOAT => r.f64(),
            #[allow(clippy::cast_precision_loss)]
            tag::INT => Ok(r.i64()? as f64),
            _ => Err(DecodeError::WrongType {
                expected: "float",
                got: "another tag",
            }),
        }
    }
}

impl EncodeMixed for f64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.f64(*self);
    }
}

impl EncodeMixed for &f64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.f64(**self);
    }
}

impl SnapshotType for bool {
    type Value = bool;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<bool, DecodeError> {
        match r.u8()? {
            tag::BOOL => r.bool(),
            _ => Err(DecodeError::WrongType {
                expected: "bool",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for bool {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.bool()
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::BOOL => r.bool(),
            _ => Err(DecodeError::WrongType {
                expected: "bool",
                got: "another tag",
            }),
        }
    }
}

impl EncodeMixed for bool {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.bool(*self);
    }
}

impl EncodeMixed for &bool {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.bool(**self);
    }
}

impl SnapshotType for () {
    type Value = ();
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<(), DecodeError> {
        match r.u8()? {
            tag::NULL => Ok(()),
            _ => Err(DecodeError::WrongType {
                expected: "null",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for () {
    fn decode_ref(_r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(())
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::NULL => Ok(()),
            _ => Err(DecodeError::WrongType {
                expected: "null",
                got: "another tag",
            }),
        }
    }
}

impl EncodeMixed for () {
    fn encode_mixed(&self, _w: &mut Writer<'_>) {}
}

impl SnapshotType for HostValue {
    type Value = HostValue;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<HostValue, DecodeError> {
        HostValue::decode(r)
    }
}

impl DecodeRef for HostValue {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        HostValue::decode(r)
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        HostValue::decode(r)
    }
}

impl EncodeMixed for HostValue {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.send(w);
    }
}

impl EncodeMixed for &HostValue {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.send(w);
    }
}

impl SnapshotType for Value {
    type Value = Value;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Value, DecodeError> {
        super::value::decode_dynamic(r)
    }
}

impl DecodeRef for Value {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        super::value::decode_dynamic(r)
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        super::value::decode_dynamic(r)
    }
}

impl EncodeMixed for Value {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        super::value::encode_dynamic(self, w);
    }
}

impl EncodeMixed for &Value {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        super::value::encode_dynamic(self, w);
    }
}

impl SnapshotType for super::Json {
    type Value = super::Json;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<super::Json, DecodeError> {
        let v = super::value::decode_dynamic(r)?;
        super::json::from_value(v)
    }
}

impl DecodeRef for super::Json {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        super::json::decode_json(r)
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let v = super::value::decode_dynamic(r)?;
        super::json::from_value(v)
    }
}

impl EncodeMixed for super::Json {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        super::json::encode_json(self, w);
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.present();
        super::json::encode_json(self, w);
    }
}

impl EncodeMixed for &super::Json {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        super::json::encode_json(self, w);
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.present();
        super::json::encode_json(self, w);
    }
}

impl<T: SnapshotType> SnapshotType for Box<T> {
    type Value = Box<T::Value>;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Self::Value, DecodeError> {
        T::decode_snapshot_dynamic(r).map(Box::new)
    }
}

impl<T: DecodeRef> DecodeRef for Box<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        T::decode_ref(r).map(Box::new)
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        T::decode_ref_dynamic(r).map(Box::new)
    }
}

impl<T: EncodeMixed + ?Sized> EncodeMixed for Box<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        (**self).encode_mixed(w);
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        (**self).encode_arg(w);
    }
}

impl SnapshotType for String {
    type Value = String;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<String, DecodeError> {
        match r.u8()? {
            tag::STRING => r.string(),
            _ => Err(DecodeError::WrongType {
                expected: "string",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for String {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.string()
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::STRING => r.string(),
            tag::REF_HANDLE => {
                let id_pos = r.position();
                let id = r.u64()?;
                let kind = r.u8()?;
                let _type_id = r.u32()?;
                if kind != handle_kind::STRING {
                    return Err(DecodeError::WrongType {
                        expected: "string",
                        got: "another handle kind",
                    });
                }
                let handle = r.adopt_handle(id_pos, id)?;
                let sr = StringRef(ObjectHandle::from_parts(handle, r.linked_arc()));
                sr.snapshot().map_err(|_| DecodeError::InvalidUtf8)
            }
            _ => Err(DecodeError::WrongType {
                expected: "string",
                got: "another tag",
            }),
        }
    }
}

impl SnapshotType for BigInt {
    type Value = BigInt;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<BigInt, DecodeError> {
        match r.u8()? {
            tag::BIGINT => r.bigint(),
            _ => Err(DecodeError::WrongType {
                expected: "bigint",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for BigInt {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.bigint()
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::BIGINT => r.bigint(),
            _ => Err(DecodeError::WrongType {
                expected: "bigint",
                got: "another tag",
            }),
        }
    }
}

impl<T: SnapshotType> SnapshotType for Vec<T> {
    type Value = Vec<T::Value>;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Self::Value, DecodeError> {
        if r.u8()? != tag::LIST {
            return Err(DecodeError::WrongType {
                expected: "list",
                got: "another tag",
            });
        }
        let n = r.count()?;
        let mut out = Vec::with_capacity(r.capacity(n));
        for _ in 0..n {
            out.push(T::decode_snapshot_dynamic(r)?);
        }
        Ok(out)
    }
}

impl<K: DecodeMapKey, V: SnapshotType> SnapshotType for Map<K, V> {
    type Value = Map<K, V::Value>;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Self::Value, DecodeError> {
        if r.u8()? != tag::MAP {
            return Err(DecodeError::WrongType {
                expected: "map",
                got: "another tag",
            });
        }
        let n = r.count()?;
        let mut out = Map::with_capacity(r.capacity(n));
        for _ in 0..n {
            let k = K::decode_map_key(r)?;
            let v = V::decode_snapshot_dynamic(r)?;
            out.insert(k, v);
        }
        Ok(out)
    }
}

impl<T: SnapshotType> SnapshotType for Option<T> {
    type Value = Option<T::Value>;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Option<T::Value>, DecodeError> {
        let pos = r.position();
        if r.u8()? == tag::NULL {
            return Ok(None);
        }
        r.seek(pos);
        Ok(Some(T::decode_snapshot_dynamic(r)?))
    }
}

impl<T: DecodeRef> DecodeRef for Option<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        if r.bool()? {
            Ok(Some(T::decode_ref(r)?))
        } else {
            Ok(None)
        }
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let pos = r.position();
        if r.u8()? == tag::NULL {
            return Ok(None);
        }
        r.seek(pos);
        Ok(Some(T::decode_ref_dynamic(r)?))
    }
}

impl<T: EncodeMixed> EncodeMixed for Option<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        match self {
            Some(v) => {
                w.bool(true);
                v.encode_mixed(w);
            }
            None => w.bool(false),
        }
    }
}

// ───────────── StringRef & StringArg ─────────────

/// Live handle to a BAML `string` (`SmallStringObject` or `StringObject`) on `bex2_heap`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct StringRef(ObjectHandle);

impl StringRef {
    /// Allocates a live BAML string on the given linked runtime.
    #[doc(hidden)]
    pub fn alloc_in(linked: &Arc<Linked>, value: &str) -> Result<Self, HandleError> {
        let handle = ObjectHandle::alloc_typed(linked, r#"{"kind":"string"}"#, |w| w.str(value))?;
        Ok(Self(handle))
    }

    /// Byte length of the UTF-8 string.
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.0.linked.api()?;
        let mut out = 0u64;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.string_len)(self.0.id(), &raw mut out) };
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "string length overflow".to_string(),
        })
    }

    /// Returns `true` if the string has 0 bytes.
    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    /// Copies the string's UTF-8 contents into an owned Rust `String`.
    pub fn snapshot(&self) -> Result<String, HandleError> {
        let api = self.0.linked.api()?;
        let bytes = run_staged_op(&self.0.linked, self.0.id(), |out, cap, len, take_id| {
            // SAFETY: valid buffers and out-pointers.
            unsafe { (api.string_read_utf8)(self.0.id(), out, cap, len, take_id) }
        })?;
        String::from_utf8(bytes).map_err(|e| HandleError::InvalidOperation {
            message: format!("invalid utf-8 in BAML string: {e}"),
        })
    }
}

impl fmt::Debug for StringRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl RefObject for StringRef {
    fn object_handle(&self) -> &ObjectHandle {
        &self.0
    }
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError> {
        Ok(Self(handle))
    }
    fn expected_handle_kind() -> u8 {
        handle_kind::STRING
    }
}

impl SnapshotType for StringRef {
    type Value = String;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<String, DecodeError> {
        match r.u8()? {
            tag::STRING => r.string(),
            _ => Err(DecodeError::WrongType {
                expected: "string",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for StringRef {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(ObjectHandle::from_parts(r.handle()?, r.linked_arc())))
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::STRING)?;
        Ok(Self(handle))
    }
}

impl EncodeMixed for StringRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.0.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.0.handle());
    }
}

impl EncodeMixed for &StringRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.0.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.0.handle());
    }
}

impl EncodeMixed for str {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.str(self);
    }
}

impl EncodeMixed for &str {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.str(self);
    }
}

impl EncodeMixed for String {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.str(self);
    }
}

impl EncodeMixed for &String {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.str(self);
    }
}

impl EncodeDynamic for StringRef {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        write_ref_handle_dynamic(&self.0, handle_kind::STRING, u32::MAX, w);
    }
}

impl FromDynamic for StringRef {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(try_read_ref_handle_dynamic(r, handle_kind::STRING)?.map(Self))
    }
}

/// Flexible argument accepting `&str`, `String`, `&String`, `&StringRef`, or `StringRef`.
#[derive(Clone)]
pub enum StringArg<'a> {
    Borrowed(&'a str),
    Owned(String),
    Ref(&'a StringRef),
    OwnedRef(StringRef),
}

impl<'a> From<&'a str> for StringArg<'a> {
    fn from(v: &'a str) -> Self {
        Self::Borrowed(v)
    }
}
impl<'a> From<&'a String> for StringArg<'a> {
    fn from(v: &'a String) -> Self {
        Self::Borrowed(v.as_str())
    }
}
impl From<String> for StringArg<'_> {
    fn from(v: String) -> Self {
        Self::Owned(v)
    }
}
impl<'a> From<&'a StringRef> for StringArg<'a> {
    fn from(v: &'a StringRef) -> Self {
        Self::Ref(v)
    }
}
impl From<StringRef> for StringArg<'_> {
    fn from(v: StringRef) -> Self {
        Self::OwnedRef(v)
    }
}

impl EncodeMixed for StringArg<'_> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        match self {
            Self::Borrowed(s) => {
                w.value_inline();
                w.str(s);
            }
            Self::Owned(s) => {
                w.value_inline();
                w.str(s);
            }
            Self::Ref(r) => w.value_handle(r.0.handle()),
            Self::OwnedRef(r) => w.value_handle(r.0.handle()),
        }
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        match self {
            Self::Ref(r) => w.arg_handle(r.0.handle()),
            Self::OwnedRef(r) => w.arg_handle(r.0.handle()),
            other => {
                w.arg_mixed();
                other.encode_mixed(w);
            }
        }
    }
}

// ───────────── BytesRef & BytesArg ─────────────

/// Live handle to a BAML `uint8array` (`BytesObject`) on `bex2_heap`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BytesRef(ObjectHandle);

impl BytesRef {
    /// Allocates a live BAML byte buffer on the given linked runtime.
    #[doc(hidden)]
    pub fn alloc_in(linked: &Arc<Linked>, data: &[u8]) -> Result<Self, HandleError> {
        let handle = ObjectHandle::alloc_typed(linked, r#"{"kind":"bytes"}"#, |w| w.bytes(data))?;
        Ok(Self(handle))
    }

    /// Length in bytes.
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.0.linked.api()?;
        let mut out = 0u64;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.bytes_len)(self.0.id(), &raw mut out) };
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "bytes length overflow".to_string(),
        })
    }

    /// Returns `true` if empty.
    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    /// Reads up to `len` bytes starting at `offset` without copying the whole buffer.
    pub fn read_at(&self, offset: usize, len: usize) -> Result<Vec<u8>, HandleError> {
        let api = self.0.linked.api()?;
        let mut out = vec![0u8; len];
        let mut read = 0usize;
        // SAFETY: `out` holds `len` writable bytes.
        let rc = unsafe {
            (api.bytes_read_at)(
                self.0.id(),
                offset as u64,
                out.as_mut_ptr(),
                out.len(),
                &raw mut read,
            )
        };
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id()));
        }
        out.truncate(read.min(out.len()));
        Ok(out)
    }

    /// Writes `data` into the buffer at `offset` (CoW-safe when aliased).
    pub fn write_at(&self, offset: usize, data: &[u8]) -> Result<(), HandleError> {
        let api = self.0.linked.api()?;
        // SAFETY: `data` is valid for its length.
        let rc =
            unsafe { (api.bytes_write_at)(self.0.id(), offset as u64, data.as_ptr(), data.len()) };
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id()));
        }
        Ok(())
    }

    /// Copies the entire buffer into an owned `Vec<u8>`.
    pub fn snapshot(&self) -> Result<Vec<u8>, Error> {
        let bytes = self.0.snapshot_bytes()?;
        let mut r = Reader::new(&bytes, &self.0.linked);
        let out = Self::decode_snapshot_dynamic(&mut r)?;
        r.finish()?;
        Ok(out)
    }
}

impl fmt::Debug for BytesRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl RefObject for BytesRef {
    fn object_handle(&self) -> &ObjectHandle {
        &self.0
    }
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError> {
        Ok(Self(handle))
    }
    fn expected_handle_kind() -> u8 {
        handle_kind::BYTES
    }
}

impl SnapshotType for BytesRef {
    type Value = Vec<u8>;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Vec<u8>, DecodeError> {
        match r.u8()? {
            tag::BYTES => r.bytes(),
            _ => Err(DecodeError::WrongType {
                expected: "bytes",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for BytesRef {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(ObjectHandle::from_parts(r.handle()?, r.linked_arc())))
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::BYTES)?;
        Ok(Self(handle))
    }
}

impl EncodeMixed for BytesRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.0.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.0.handle());
    }
}

impl EncodeMixed for &BytesRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.0.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.0.handle());
    }
}

impl EncodeMixed for [u8] {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.bytes(self);
    }
}

impl EncodeMixed for &[u8] {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.bytes(self);
    }
}

impl EncodeMixed for Vec<u8> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.bytes(self);
    }
}

impl EncodeMixed for &Vec<u8> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.bytes(self);
    }
}

impl EncodeDynamic for BytesRef {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        write_ref_handle_dynamic(&self.0, handle_kind::BYTES, u32::MAX, w);
    }
}

impl FromDynamic for BytesRef {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(try_read_ref_handle_dynamic(r, handle_kind::BYTES)?.map(Self))
    }
}

/// Flexible argument accepting `&[u8]`, `&Vec<u8>`, `Vec<u8>`, `&BytesRef`, or `BytesRef`.
#[derive(Clone)]
pub enum BytesArg<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
    Ref(&'a BytesRef),
    OwnedRef(BytesRef),
}

impl<'a> From<&'a [u8]> for BytesArg<'a> {
    fn from(v: &'a [u8]) -> Self {
        Self::Borrowed(v)
    }
}
impl<'a> From<&'a Vec<u8>> for BytesArg<'a> {
    fn from(v: &'a Vec<u8>) -> Self {
        Self::Borrowed(v.as_slice())
    }
}
impl From<Vec<u8>> for BytesArg<'_> {
    fn from(v: Vec<u8>) -> Self {
        Self::Owned(v)
    }
}
impl<'a> From<&'a BytesRef> for BytesArg<'a> {
    fn from(v: &'a BytesRef) -> Self {
        Self::Ref(v)
    }
}
impl From<BytesRef> for BytesArg<'_> {
    fn from(v: BytesRef) -> Self {
        Self::OwnedRef(v)
    }
}

impl EncodeMixed for BytesArg<'_> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        match self {
            Self::Borrowed(b) => {
                w.value_inline();
                w.bytes(b);
            }
            Self::Owned(b) => {
                w.value_inline();
                w.bytes(b);
            }
            Self::Ref(r) => w.value_handle(r.0.handle()),
            Self::OwnedRef(r) => w.value_handle(r.0.handle()),
        }
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        match self {
            Self::Ref(r) => w.arg_handle(r.0.handle()),
            Self::OwnedRef(r) => w.arg_handle(r.0.handle()),
            other => {
                w.arg_mixed();
                other.encode_mixed(w);
            }
        }
    }
}

// ───────────── BigIntRef & BigIntArg ─────────────

/// Live handle to a BAML `bigint` on `bex2_heap`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BigIntRef(ObjectHandle);

impl BigIntRef {
    /// Allocates a live BAML `bigint` on the given linked runtime.
    #[doc(hidden)]
    pub fn alloc_in(linked: &Arc<Linked>, value: &BigInt) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let (sign, mag) = value.to_bytes_le();
        let neg = u8::from(sign == Sign::Minus);
        let mag_slice: &[u8] = if sign == Sign::NoSign { &[] } else { &mag };
        let mut out_handle = 0u64;
        // SAFETY: valid slice and out-pointer.
        let rc = unsafe {
            (api.bigint_from_words)(
                neg,
                mag_slice.as_ptr(),
                mag_slice.len(),
                &raw mut out_handle,
            )
        };
        if rc != OK {
            return Err(linked.map_handle_error(rc, 0));
        }
        Ok(Self(ObjectHandle::from_raw(out_handle, Arc::clone(linked))))
    }

    /// Reads the `bigint` into a Rust `num_bigint::BigInt`.
    pub fn snapshot(&self) -> Result<BigInt, HandleError> {
        let api = self.0.linked.api()?;
        let mut negative = 0u8;
        let bytes = run_staged_op(&self.0.linked, self.0.id(), |out, cap, len, take_id| {
            // SAFETY: valid buffers and out-pointers.
            unsafe { (api.bigint_to_words)(self.0.id(), &raw mut negative, out, cap, len, take_id) }
        })?;
        if bytes.is_empty() {
            return Ok(BigInt::from(0));
        }
        let sign = if negative != 0 {
            Sign::Minus
        } else {
            Sign::Plus
        };
        Ok(BigInt::from_bytes_le(sign, &bytes))
    }
}

impl fmt::Debug for BigIntRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl RefObject for BigIntRef {
    fn object_handle(&self) -> &ObjectHandle {
        &self.0
    }
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError> {
        Ok(Self(handle))
    }
    fn expected_handle_kind() -> u8 {
        handle_kind::BIGINT
    }
}

impl SnapshotType for BigIntRef {
    type Value = BigInt;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<BigInt, DecodeError> {
        match r.u8()? {
            tag::BIGINT => r.bigint(),
            _ => Err(DecodeError::WrongType {
                expected: "bigint",
                got: "another tag",
            }),
        }
    }
}

impl DecodeRef for BigIntRef {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(ObjectHandle::from_parts(r.handle()?, r.linked_arc())))
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::BIGINT)?;
        Ok(Self(handle))
    }
}

impl EncodeMixed for BigIntRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.0.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.0.handle());
    }
}

impl EncodeMixed for &BigIntRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.0.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.0.handle());
    }
}

impl EncodeMixed for BigInt {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.bigint(self);
    }
}

impl EncodeMixed for &BigInt {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.bigint(self);
    }
}

impl EncodeDynamic for BigIntRef {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        write_ref_handle_dynamic(&self.0, handle_kind::BIGINT, u32::MAX, w);
    }
}

impl FromDynamic for BigIntRef {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(try_read_ref_handle_dynamic(r, handle_kind::BIGINT)?.map(Self))
    }
}

/// Flexible argument accepting `&BigInt`, `BigInt`, `&BigIntRef`, or `BigIntRef`.
#[derive(Clone)]
pub enum BigIntArg<'a> {
    Borrowed(&'a BigInt),
    Owned(BigInt),
    Ref(&'a BigIntRef),
    OwnedRef(BigIntRef),
}

impl<'a> From<&'a BigInt> for BigIntArg<'a> {
    fn from(v: &'a BigInt) -> Self {
        Self::Borrowed(v)
    }
}
impl From<BigInt> for BigIntArg<'_> {
    fn from(v: BigInt) -> Self {
        Self::Owned(v)
    }
}
impl<'a> From<&'a BigIntRef> for BigIntArg<'a> {
    fn from(v: &'a BigIntRef) -> Self {
        Self::Ref(v)
    }
}
impl From<BigIntRef> for BigIntArg<'_> {
    fn from(v: BigIntRef) -> Self {
        Self::OwnedRef(v)
    }
}

impl EncodeMixed for BigIntArg<'_> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        match self {
            Self::Borrowed(b) => {
                w.value_inline();
                w.bigint(b);
            }
            Self::Owned(b) => {
                w.value_inline();
                w.bigint(b);
            }
            Self::Ref(r) => w.value_handle(r.0.handle()),
            Self::OwnedRef(r) => w.value_handle(r.0.handle()),
        }
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        match self {
            Self::Ref(r) => w.arg_handle(r.0.handle()),
            Self::OwnedRef(r) => w.arg_handle(r.0.handle()),
            other => {
                w.arg_mixed();
                other.encode_mixed(w);
            }
        }
    }
}

// ───────────── ListRef<T> ─────────────

/// Live handle to a mutable BAML list (`T[]`) on `bex2_heap`.
pub struct ListRef<T> {
    inner: ObjectHandle,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for ListRef<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> PartialEq for ListRef<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T> Eq for ListRef<T> {}

impl<T> Hash for ListRef<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.inner.hash(state);
    }
}

impl<T> fmt::Debug for ListRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl<T> RefObject for ListRef<T> {
    fn object_handle(&self) -> &ObjectHandle {
        &self.inner
    }
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
    fn expected_handle_kind() -> u8 {
        handle_kind::LIST
    }
}

impl<T> ListRef<T> {
    /// Current length of the list.
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.inner.linked.api()?;
        let mut out = 0u64;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.list_len)(self.inner.id(), &raw mut out) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "list length overflow".to_string(),
        })
    }

    /// Returns `true` if the list has 0 elements.
    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    /// Replaces the element at `index` using mixed-mode encoding.
    pub fn set(&self, index: usize, value: impl EncodeMixed) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_mixed(w))?;
        self.inner.linked.ensure_reader_for_sent(&sent)?;
        // SAFETY: valid buffer.
        let rc = unsafe { (api.list_set)(self.inner.id(), index as u64, buf.as_ptr(), buf.len()) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    /// Inserts an element at `index` (`0..=len`).
    pub fn insert(&self, index: usize, value: impl EncodeMixed) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_mixed(w))?;
        self.inner.linked.ensure_reader_for_sent(&sent)?;
        // SAFETY: valid buffer.
        let rc =
            unsafe { (api.list_insert)(self.inner.id(), index as u64, buf.as_ptr(), buf.len()) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    /// Appends an element to the end of the list.
    pub fn push(&self, value: impl EncodeMixed) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_mixed(w))?;
        self.inner.linked.ensure_reader_for_sent(&sent)?;
        // SAFETY: valid buffer.
        let rc = unsafe { (api.list_push)(self.inner.id(), buf.as_ptr(), buf.len()) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    /// Removes all elements from the list.
    pub fn clear(&self) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        // SAFETY: plain C ABI call.
        let rc = unsafe { (api.list_clear)(self.inner.id()) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        Ok(())
    }
}

impl<T: DecodeRef> ListRef<T> {
    /// Reads the element at `index`.
    pub fn get(&self, index: usize) -> Result<T, Error> {
        let api = self.inner.linked.api()?;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe { (api.list_get)(self.inner.id(), index as u64, out, cap, len, take_id) }
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = T::decode_ref_dynamic(&mut r)?;
        r.finish()?;
        Ok(v)
    }

    /// Pops and returns the last element, or `Ok(None)` if the list is empty.
    pub fn pop(&self) -> Result<Option<T>, Error> {
        const EMPTY: i32 = 2;
        let api = self.inner.linked.api()?;
        let mut stack = [0u8; SMALL_BUF];
        let mut out_len = 0usize;
        let mut take_id = 0u64;
        // SAFETY: valid buffers and out-pointers.
        let rc = unsafe {
            (api.list_pop)(
                self.inner.id(),
                stack.as_mut_ptr(),
                stack.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        };
        let bytes = match rc {
            OK => stack[..out_len.min(stack.len())].to_vec(),
            TOO_SMALL => self.inner.linked.take_staged(take_id, out_len)?,
            EMPTY => return Ok(None),
            other => {
                return Err(self
                    .inner
                    .linked
                    .map_handle_error(other, self.inner.id())
                    .into());
            }
        };
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = T::decode_ref_dynamic(&mut r)?;
        r.finish()?;
        Ok(Some(v))
    }

    /// Removes and returns the element at `index`.
    pub fn remove(&self, index: usize) -> Result<T, Error> {
        let api = self.inner.linked.api()?;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe { (api.list_remove)(self.inner.id(), index as u64, out, cap, len, take_id) }
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = T::decode_ref_dynamic(&mut r)?;
        r.finish()?;
        Ok(v)
    }

    /// Atomically returns a `Vec<T>` of elements in `[start, end)`.
    pub fn slice(&self, start: usize, end: usize) -> Result<Vec<T>, Error> {
        let api = self.inner.linked.api()?;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe {
                    (api.list_slice)(
                        self.inner.id(),
                        start as u64,
                        end as u64,
                        out,
                        cap,
                        len,
                        take_id,
                    )
                }
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let count = r.count()?;
        let mut items = Vec::with_capacity(r.capacity(count));
        for _ in 0..count {
            items.push(T::decode_ref_dynamic(&mut r)?);
        }
        r.finish()?;
        Ok(items)
    }
}

impl<T: SnapshotType> ListRef<T> {
    /// Eagerly snapshots the entire list into an owned `Vec<T::Value>`.
    pub fn snapshot(&self) -> Result<Vec<T::Value>, Error> {
        let bytes = self.inner.snapshot_bytes()?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let out = Self::decode_snapshot_dynamic(&mut r)?;
        r.finish()?;
        Ok(out)
    }
}

impl<T: SnapshotType> SnapshotType for ListRef<T> {
    type Value = Vec<T::Value>;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Vec<T::Value>, DecodeError> {
        if r.u8()? != tag::LIST {
            return Err(DecodeError::WrongType {
                expected: "list",
                got: "another tag",
            });
        }
        let n = r.count()?;
        let mut out = Vec::with_capacity(r.capacity(n));
        for _ in 0..n {
            out.push(T::decode_snapshot_dynamic(r)?);
        }
        Ok(out)
    }
}

impl<T: DecodeRef> DecodeRef for ListRef<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: ObjectHandle::from_parts(r.handle()?, r.linked_arc()),
            _marker: PhantomData,
        })
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::LIST)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}

impl<T> EncodeMixed for ListRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<T> EncodeMixed for &ListRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<T> EncodeDynamic for ListRef<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        write_ref_handle_dynamic(&self.inner, handle_kind::LIST, u32::MAX, w);
    }
}

impl<T> FromDynamic for ListRef<T> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(
            try_read_ref_handle_dynamic(r, handle_kind::LIST)?.map(|inner| Self {
                inner,
                _marker: PhantomData,
            }),
        )
    }
}

// ───────────── MapRef<K, V> ─────────────

/// Decodes a native map key from the inline self-describing wire format emitted
/// by `baml_lib_map_keys` / `baml_lib_map_entries` and `baml_lib_snapshot`.
pub trait DecodeMapKey: Sized + Eq + Hash {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
}

impl DecodeMapKey for String {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::STRING => r.string(),
            _ => Err(DecodeError::WrongType {
                expected: "string map key",
                got: "another tag",
            }),
        }
    }
}

impl DecodeMapKey for i64 {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::INT => r.i64(),
            _ => Err(DecodeError::WrongType {
                expected: "int map key",
                got: "another tag",
            }),
        }
    }
}

impl DecodeMapKey for bool {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::BOOL => r.bool(),
            _ => Err(DecodeError::WrongType {
                expected: "bool map key",
                got: "another tag",
            }),
        }
    }
}

/// A value that can be used to look up / set / delete a key in a `MapRef<K, V>`.
pub trait MapKeyInput<K>: EncodeMixed {}

impl MapKeyInput<String> for str {}
impl MapKeyInput<String> for &str {}
impl MapKeyInput<String> for String {}
impl MapKeyInput<String> for &String {}
impl MapKeyInput<String> for StringRef {}
impl MapKeyInput<String> for &StringRef {}
impl MapKeyInput<String> for StringArg<'_> {}
impl MapKeyInput<i64> for i64 {}
impl MapKeyInput<i64> for &i64 {}
impl MapKeyInput<bool> for bool {}
impl MapKeyInput<bool> for &bool {}

/// Live handle to a mutable BAML map (`map<K, V>`) on `bex2_heap`.
pub struct MapRef<K, V> {
    inner: ObjectHandle,
    _marker: PhantomData<fn() -> (K, V)>,
}

impl<K, V> Clone for MapRef<K, V> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            _marker: PhantomData,
        }
    }
}

impl<K, V> PartialEq for MapRef<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<K, V> Eq for MapRef<K, V> {}

impl<K, V> Hash for MapRef<K, V> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.inner.hash(state);
    }
}

impl<K, V> fmt::Debug for MapRef<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl<K, V> RefObject for MapRef<K, V> {
    fn object_handle(&self) -> &ObjectHandle {
        &self.inner
    }
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
    fn expected_handle_kind() -> u8 {
        handle_kind::MAP
    }
}

impl<K, V> MapRef<K, V> {
    /// Current number of entries in the map.
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.inner.linked.api()?;
        let mut out = 0u64;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.map_len)(self.inner.id(), &raw mut out) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "map length overflow".to_string(),
        })
    }

    /// Returns `true` if the map has 0 entries.
    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    /// Returns `true` if `key` exists in the map.
    pub fn contains_key(&self, key: impl MapKeyInput<K>) -> Result<bool, HandleError> {
        let api = self.inner.linked.api()?;
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_mixed(w))?;
        let mut present = 0u8;
        // SAFETY: valid buffer and out-pointer.
        let rc =
            unsafe { (api.map_has)(self.inner.id(), kbuf.as_ptr(), kbuf.len(), &raw mut present) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(present != 0)
    }

    /// Inserts or updates the entry for `key`.
    pub fn set(
        &self,
        key: impl MapKeyInput<K>,
        value: impl EncodeMixed,
    ) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut kbuf = EncodeBuf::new();
        let ksent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_mixed(w))?;
        let mut vbuf = EncodeBuf::new();
        let vsent =
            match encode_for_handle_op(&mut vbuf, &self.inner.linked, |w| value.encode_mixed(w)) {
                Ok(s) => s,
                Err(e) => {
                    ksent.undo();
                    return Err(e);
                }
            };
        if let Err(e) = self.inner.linked.ensure_reader_for_sent(&vsent) {
            ksent.undo();
            vsent.undo();
            return Err(e);
        }
        // SAFETY: valid buffers.
        let rc = unsafe {
            (api.map_set)(
                self.inner.id(),
                kbuf.as_ptr(),
                kbuf.len(),
                vbuf.as_ptr(),
                vbuf.len(),
            )
        };
        if rc != OK {
            ksent.undo();
            vsent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(ksent.pins);
        drop(vsent.pins);
        Ok(())
    }

    /// Removes all entries from the map.
    pub fn clear(&self) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        // SAFETY: plain C ABI call.
        let rc = unsafe { (api.map_clear)(self.inner.id()) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        Ok(())
    }
}

impl<K, V: DecodeRef> MapRef<K, V> {
    /// Looks up `key`. Distinguishes missing key (`Ok(None)`) from a present
    /// `null` value (`Ok(Some(None))` when `V = Option<_>`).
    pub fn get(&self, key: impl MapKeyInput<K>) -> Result<Option<V>, Error> {
        let api = self.inner.linked.api()?;
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_mixed(w))?;
        let mut present = 0u8;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe {
                    (api.map_get)(
                        self.inner.id(),
                        kbuf.as_ptr(),
                        kbuf.len(),
                        &raw mut present,
                        out,
                        cap,
                        len,
                        take_id,
                    )
                }
            },
        );
        drop(sent.pins);
        let bytes = bytes?;
        if present == 0 {
            return Ok(None);
        }
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = V::decode_ref_dynamic(&mut r)?;
        r.finish()?;
        Ok(Some(v))
    }

    /// Removes and returns the value for `key`, or `Ok(None)` if absent.
    pub fn delete(&self, key: impl MapKeyInput<K>) -> Result<Option<V>, Error> {
        let api = self.inner.linked.api()?;
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_mixed(w))?;
        let mut present = 0u8;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe {
                    (api.map_delete)(
                        self.inner.id(),
                        kbuf.as_ptr(),
                        kbuf.len(),
                        &raw mut present,
                        out,
                        cap,
                        len,
                        take_id,
                    )
                }
            },
        );
        drop(sent.pins);
        let bytes = bytes?;
        if present == 0 {
            return Ok(None);
        }
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = V::decode_ref_dynamic(&mut r)?;
        r.finish()?;
        Ok(Some(v))
    }
}

impl<K: DecodeMapKey, V> MapRef<K, V> {
    /// Returns all keys in insertion order.
    pub fn keys(&self) -> Result<Vec<K>, Error> {
        let api = self.inner.linked.api()?;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe { (api.map_keys)(self.inner.id(), out, cap, len, take_id) }
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let count = r.count()?;
        let mut out = Vec::with_capacity(r.capacity(count));
        for _ in 0..count {
            out.push(K::decode_map_key(&mut r)?);
        }
        r.finish()?;
        Ok(out)
    }
}

impl<K: DecodeMapKey, V: DecodeRef> MapRef<K, V> {
    /// Returns all `(key, value)` pairs in insertion order.
    pub fn entries(&self) -> Result<Vec<(K, V)>, Error> {
        let api = self.inner.linked.api()?;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe { (api.map_entries)(self.inner.id(), out, cap, len, take_id) }
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let count = r.count()?;
        let mut out = Vec::with_capacity(r.capacity(count));
        for _ in 0..count {
            let k = K::decode_map_key(&mut r)?;
            let v = V::decode_ref_dynamic(&mut r)?;
            out.push((k, v));
        }
        r.finish()?;
        Ok(out)
    }
}

impl<K: DecodeMapKey, V: SnapshotType> MapRef<K, V> {
    /// Eagerly snapshots the map into an owned `Map<K, V::Value>`.
    pub fn snapshot(&self) -> Result<Map<K, V::Value>, Error> {
        let bytes = self.inner.snapshot_bytes()?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let out = Self::decode_snapshot_dynamic(&mut r)?;
        r.finish()?;
        Ok(out)
    }
}

impl<K: DecodeMapKey, V: SnapshotType> SnapshotType for MapRef<K, V> {
    type Value = Map<K, V::Value>;
    fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Map<K, V::Value>, DecodeError> {
        if r.u8()? != tag::MAP {
            return Err(DecodeError::WrongType {
                expected: "map",
                got: "another tag",
            });
        }
        let n = r.count()?;
        let mut out = Map::with_capacity(r.capacity(n));
        for _ in 0..n {
            let k = K::decode_map_key(r)?;
            let v = V::decode_snapshot_dynamic(r)?;
            out.insert(k, v);
        }
        Ok(out)
    }
}

impl<K, V> DecodeRef for MapRef<K, V> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: ObjectHandle::from_parts(r.handle()?, r.linked_arc()),
            _marker: PhantomData,
        })
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::MAP)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}

impl<K, V> EncodeMixed for MapRef<K, V> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<K, V> EncodeMixed for &MapRef<K, V> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<K, V> EncodeDynamic for MapRef<K, V> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        write_ref_handle_dynamic(&self.inner, handle_kind::MAP, u32::MAX, w);
    }
}

impl<K, V> FromDynamic for MapRef<K, V> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(
            try_read_ref_handle_dynamic(r, handle_kind::MAP)?.map(|inner| Self {
                inner,
                _marker: PhantomData,
            }),
        )
    }
}

// ───────────── TupleRef<T> ─────────────

/// Live handle to an immutable BAML tuple on `bex2_heap`.
pub struct TupleRef<T> {
    inner: ObjectHandle,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for TupleRef<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> PartialEq for TupleRef<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T> Eq for TupleRef<T> {}

impl<T> Hash for TupleRef<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.inner.hash(state);
    }
}

impl<T> fmt::Debug for TupleRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl<T> RefObject for TupleRef<T> {
    fn object_handle(&self) -> &ObjectHandle {
        &self.inner
    }
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
    fn expected_handle_kind() -> u8 {
        handle_kind::TUPLE
    }
}

impl<T> TupleRef<T> {
    /// Arity of the tuple.
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.inner.linked.api()?;
        let mut out = 0u64;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.tuple_len)(self.inner.id(), &raw mut out) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "tuple length overflow".to_string(),
        })
    }

    /// Returns `true` if empty.
    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    /// Reads element `index` decoded as `E`.
    fn get_at<E: DecodeRef>(&self, index: usize) -> Result<E, Error> {
        let api = self.inner.linked.api()?;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| {
                // SAFETY: valid buffers and out-pointers.
                unsafe { (api.tuple_get)(self.inner.id(), index as u64, out, cap, len, take_id) }
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = E::decode_ref_dynamic(&mut r)?;
        r.finish()?;
        Ok(v)
    }
}

impl<T> DecodeRef for TupleRef<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: ObjectHandle::from_parts(r.handle()?, r.linked_arc()),
            _marker: PhantomData,
        })
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::TUPLE)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}

impl<T> EncodeMixed for TupleRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<T> EncodeMixed for &TupleRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<T> EncodeDynamic for TupleRef<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        write_ref_handle_dynamic(&self.inner, handle_kind::TUPLE, u32::MAX, w);
    }
}

impl<T> FromDynamic for TupleRef<T> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(
            try_read_ref_handle_dynamic(r, handle_kind::TUPLE)?.map(|inner| Self {
                inner,
                _marker: PhantomData,
            }),
        )
    }
}

macro_rules! impl_tuple_ref {
    ($n:expr; $($t:ident $idx:tt $getter:ident),+) => {
        impl<$($t: DecodeRef),+> TupleRef<($($t,)+)> {
            $(
                pub fn $getter(&self) -> Result<$t, Error> {
                    self.get_at::<$t>($idx)
                }
            )+
        }

        impl<$($t: SnapshotType),+> TupleRef<($($t,)+)> {
            pub fn snapshot(&self) -> Result<($($t::Value,)+), Error> {
                let bytes = self.inner.snapshot_bytes()?;
                let mut r = Reader::new(&bytes, &self.inner.linked);
                let out = <Self as SnapshotType>::decode_snapshot_dynamic(&mut r)?;
                r.finish()?;
                Ok(out)
            }
        }

        impl<$($t: SnapshotType),+> SnapshotType for TupleRef<($($t,)+)> {
            type Value = ($($t::Value,)+);
            fn decode_snapshot_dynamic(r: &mut Reader<'_>) -> Result<Self::Value, DecodeError> {
                if r.u8()? != tag::TUPLE {
                    return Err(DecodeError::WrongType {
                        expected: "tuple",
                        got: "another tag",
                    });
                }
                let n = r.count()?;
                if n != $n {
                    return Err(DecodeError::WrongType {
                        expected: "matching tuple arity",
                        got: "different tuple arity",
                    });
                }
                Ok(($($t::decode_snapshot_dynamic(r)?,)+))
            }
        }

        impl<$($t: EncodeMixed),+> EncodeMixed for ($($t,)+) {
            fn encode_mixed(&self, w: &mut Writer<'_>) {
                w.value_inline();
                $(self.$idx.encode_mixed(w);)+
            }
        }

        impl<$($t: EncodeMixed),+> EncodeMixed for &($($t,)+) {
            fn encode_mixed(&self, w: &mut Writer<'_>) {
                w.value_inline();
                $(self.$idx.encode_mixed(w);)+
            }
        }
    };
}

impl_tuple_ref!(1; A 0 get_0);
impl_tuple_ref!(2; A 0 get_0, B 1 get_1);
impl_tuple_ref!(3; A 0 get_0, B 1 get_1, C 2 get_2);
impl_tuple_ref!(4; A 0 get_0, B 1 get_1, C 2 get_2, D 3 get_3);
impl_tuple_ref!(5; A 0 get_0, B 1 get_1, C 2 get_2, D 3 get_3, E 4 get_4);
impl_tuple_ref!(6; A 0 get_0, B 1 get_1, C 2 get_2, D 3 get_3, E 4 get_4, F 5 get_5);
impl_tuple_ref!(7; A 0 get_0, B 1 get_1, C 2 get_2, D 3 get_3, E 4 get_4, F 5 get_5, G 6 get_6);
impl_tuple_ref!(8; A 0 get_0, B 1 get_1, C 2 get_2, D 3 get_3, E 4 get_4, F 5 get_5, G 6 get_6, H 7 get_7);

// ───────────── FutureRef<T, E> ─────────────

/// Live handle to an in-flight BAML `Future<T, E>` on `bex2_heap`.
///
/// Implements [`IntoFuture`], so `fut.await?` resolves directly to `T` (`Ref(T)`),
/// while keeping `FutureRef` `Clone`, `PartialEq`, `Eq`, `Hash`, and `Unpin`.
pub struct FutureRef<T, E = Infallible> {
    inner: ObjectHandle,
    _marker: PhantomData<fn() -> Result<T, E>>,
}

impl<T, E> Clone for FutureRef<T, E> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T, E> PartialEq for FutureRef<T, E> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T, E> Eq for FutureRef<T, E> {}

impl<T, E> Hash for FutureRef<T, E> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.inner.hash(state);
    }
}

impl<T, E> fmt::Debug for FutureRef<T, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl<T, E> RefObject for FutureRef<T, E> {
    fn object_handle(&self) -> &ObjectHandle {
        &self.inner
    }
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
    fn expected_handle_kind() -> u8 {
        handle_kind::FUTURE
    }
}

impl<T, E> FutureRef<T, E> {
    /// Requests cancellation of the underlying BAML future via `baml_lib_future_cancel`.
    /// Returns `Ok(true)` if cancellation was delivered, `Ok(false)` if already settled.
    pub fn cancel(&self) -> Result<bool, HandleError> {
        let api = self.inner.linked.api()?;
        let mut cancelled = 0u8;
        // SAFETY: valid out-pointer.
        let rc = unsafe { (api.future_cancel)(self.inner.id(), &raw mut cancelled) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        Ok(cancelled != 0)
    }
}

/// Future returned by `IntoFuture` on [`FutureRef`].
pub struct FutureAwait<T, E = Infallible> {
    fut: Pin<Box<dyn Future<Output = Result<T, Error<E>>> + Send>>,
}

impl<T, E> Future for FutureAwait<T, E> {
    type Output = Result<T, Error<E>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.fut.as_mut().poll(cx)
    }
}

impl<T, E> FutureRef<T, E>
where
    T: DecodeRef + Send + 'static,
    E: FromDynamic + Send + 'static,
{
    /// Awaits this future with a timeout in milliseconds (0 = no timeout).
    pub fn await_with_timeout(self, timeout_ms: u64) -> FutureAwait<T, E> {
        let linked = Arc::clone(&self.inner.linked);
        let handle = self.inner.handle.clone();
        FutureAwait {
            fut: Box::pin(async move {
                super::library::await_future_ref(
                    linked,
                    handle,
                    timeout_ms,
                    T::decode_ref_dynamic,
                    E::from_dynamic,
                )
                .await
            }),
        }
    }

    /// Blocks the current thread until this future settles (for `ClientMode::Sync`).
    pub fn await_sync(self) -> Result<T, Error<E>> {
        super::host::block_on_simple(self.await_with_timeout(0))
    }
}

impl<T, E> IntoFuture for FutureRef<T, E>
where
    T: DecodeRef + Send + 'static,
    E: FromDynamic + Send + 'static,
{
    type Output = Result<T, Error<E>>;
    type IntoFuture = FutureAwait<T, E>;

    fn into_future(self) -> Self::IntoFuture {
        self.await_with_timeout(0)
    }
}

impl<T, E> DecodeRef for FutureRef<T, E> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            inner: ObjectHandle::from_parts(r.handle()?, r.linked_arc()),
            _marker: PhantomData,
        })
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::FUTURE)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}

impl<T, E> EncodeMixed for FutureRef<T, E> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<T, E> EncodeMixed for &FutureRef<T, E> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.handle(self.inner.handle());
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<T, E> EncodeDynamic for FutureRef<T, E> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        write_ref_handle_dynamic(&self.inner, handle_kind::FUTURE, u32::MAX, w);
    }
}

impl<T, E> FromDynamic for FutureRef<T, E> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(
            try_read_ref_handle_dynamic(r, handle_kind::FUTURE)?.map(|inner| Self {
                inner,
                _marker: PhantomData,
            }),
        )
    }
}

// ───────────── FnRef (BamlFunction ref-mode support) ─────────────

/// Bridge3 alias for function handles (`FnRef<Args, Ret, Throws>`).
pub type FnRef<Args, Ret, Throws = Infallible> = BamlFunction<Args, Ret, Throws>;

impl<Args, Ret, Throws> DecodeRef for BamlFunction<Args, Ret, Throws> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Self::decode(r)
    }
    fn decode_ref_dynamic(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let pos = r.position();
        match r.u8()? {
            tag::REF_HANDLE => {
                let id_pos = r.position();
                let id = r.u64()?;
                let kind = r.u8()?;
                let _type_id = r.u32()?;
                if kind != handle_kind::FUNCTION {
                    return Err(DecodeError::WrongType {
                        expected: "function handle",
                        got: "another handle kind",
                    });
                }
                let handle = r.adopt_handle(id_pos, id)?;
                Ok(Self::from_library_parts(handle, r.linked_arc()))
            }
            tag::HANDLE => {
                let id_pos = r.position();
                let id = r.u64()?;
                if r.u8()? != handle_kind::FUNCTION {
                    return Err(DecodeError::WrongType {
                        expected: "function handle",
                        got: "another handle kind",
                    });
                }
                let handle = r.adopt_handle(id_pos, id)?;
                Ok(Self::from_library_parts(handle, r.linked_arc()))
            }
            _ => {
                r.seek(pos);
                Err(DecodeError::WrongType {
                    expected: "function handle",
                    got: "another tag",
                })
            }
        }
    }
}

impl<Args, Ret, Throws> EncodeMixed for BamlFunction<Args, Ret, Throws> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.present();
        self.encode(w);
    }
}

impl<Args, Ret, Throws> EncodeMixed for &BamlFunction<Args, Ret, Throws> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
    fn encode_arg(&self, w: &mut Writer<'_>) {
        w.present();
        self.encode(w);
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws>
where
    Args: super::FunctionArgs,
    Ret: DecodeRef,
    Throws: FromDynamic,
{
    /// Calls this function handle asynchronously returning `Ref(Ret)` (`TARGET_RETURN_HANDLE`).
    pub async fn call_ref(&self, args: Args) -> Result<Ret, Error<Throws>> {
        self.call_ref_with_options(args, CallOptions::default())
            .await
    }

    /// [`call_ref`](Self::call_ref) with per-call options.
    pub async fn call_ref_with_options(
        &self,
        args: Args,
        options: impl Into<CallOptions>,
    ) -> Result<Ret, Error<Throws>> {
        let (handle, linked) = self.library_target_ref()?;
        super::library::call_target(
            Arc::clone(linked),
            TARGET_CALLABLE | TARGET_RETURN_HANDLE,
            handle.id(),
            Some(handle.clone()),
            options.into(),
            |w| {
                w.count(Args::ARITY);
                args.encode_args(w);
                Ok(())
            },
            Ret::decode_ref_dynamic,
            Throws::from_dynamic,
        )
        .await
    }

    /// Calls this function handle synchronously returning `Ref(Ret)` (`TARGET_RETURN_HANDLE`).
    pub fn call_ref_sync(&self, args: Args) -> Result<Ret, Error<Throws>> {
        self.call_ref_sync_with_options(args, CallOptions::default())
    }

    /// [`call_ref_sync`](Self::call_ref_sync) with per-call options.
    pub fn call_ref_sync_with_options(
        &self,
        args: Args,
        options: impl Into<CallOptions>,
    ) -> Result<Ret, Error<Throws>> {
        let (handle, linked) = self.library_target_ref()?;
        super::library::call_target_sync(
            linked,
            TARGET_CALLABLE | TARGET_RETURN_HANDLE,
            handle.id(),
            Some(handle.clone()),
            options.into(),
            |w| {
                w.count(Args::ARITY);
                args.encode_args(w);
                Ok(())
            },
            Ret::decode_ref_dynamic,
            Throws::from_dynamic,
        )
    }
}

// ───────────── Ergonomic Input Wrappers (MaybeArg, IntoListArg, IntoMapArg) ─────────────

/// Ergonomic optional argument wrapper for constructors and optional parameters.
///
/// Only `Option<T>` implements `From<Option<_>> for MaybeArg<T>`, so bare `None`
/// compiles with zero turbofish, while `T` (or any concrete type with a `From`
/// impl into `MaybeArg<T>`) can be passed directly without `Some(...)`.
pub struct MaybeArg<T>(pub Option<T>);

impl<T> From<Option<T>> for MaybeArg<T> {
    fn from(v: Option<T>) -> Self {
        Self(v)
    }
}

impl<T> From<T> for MaybeArg<T> {
    fn from(v: T) -> Self {
        Self(Some(v))
    }
}

impl<'a> From<&'a str> for MaybeArg<StringArg<'a>> {
    fn from(v: &'a str) -> Self {
        Self(Some(StringArg::Borrowed(v)))
    }
}
impl<'a> From<&'a String> for MaybeArg<StringArg<'a>> {
    fn from(v: &'a String) -> Self {
        Self(Some(StringArg::Borrowed(v.as_str())))
    }
}
impl From<String> for MaybeArg<StringArg<'_>> {
    fn from(v: String) -> Self {
        Self(Some(StringArg::Owned(v)))
    }
}
impl<'a> From<&'a StringRef> for MaybeArg<StringArg<'a>> {
    fn from(v: &'a StringRef) -> Self {
        Self(Some(StringArg::Ref(v)))
    }
}
impl From<StringRef> for MaybeArg<StringArg<'_>> {
    fn from(v: StringRef) -> Self {
        Self(Some(StringArg::OwnedRef(v)))
    }
}

impl<'a> From<&'a [u8]> for MaybeArg<BytesArg<'a>> {
    fn from(v: &'a [u8]) -> Self {
        Self(Some(BytesArg::Borrowed(v)))
    }
}
impl<'a> From<&'a Vec<u8>> for MaybeArg<BytesArg<'a>> {
    fn from(v: &'a Vec<u8>) -> Self {
        Self(Some(BytesArg::Borrowed(v.as_slice())))
    }
}
impl From<Vec<u8>> for MaybeArg<BytesArg<'_>> {
    fn from(v: Vec<u8>) -> Self {
        Self(Some(BytesArg::Owned(v)))
    }
}
impl<'a> From<&'a BytesRef> for MaybeArg<BytesArg<'a>> {
    fn from(v: &'a BytesRef) -> Self {
        Self(Some(BytesArg::Ref(v)))
    }
}
impl From<BytesRef> for MaybeArg<BytesArg<'_>> {
    fn from(v: BytesRef) -> Self {
        Self(Some(BytesArg::OwnedRef(v)))
    }
}

impl<'a> From<&'a BigInt> for MaybeArg<BigIntArg<'a>> {
    fn from(v: &'a BigInt) -> Self {
        Self(Some(BigIntArg::Borrowed(v)))
    }
}
impl From<BigInt> for MaybeArg<BigIntArg<'_>> {
    fn from(v: BigInt) -> Self {
        Self(Some(BigIntArg::Owned(v)))
    }
}
impl<'a> From<&'a BigIntRef> for MaybeArg<BigIntArg<'a>> {
    fn from(v: &'a BigIntRef) -> Self {
        Self(Some(BigIntArg::Ref(v)))
    }
}
impl From<BigIntRef> for MaybeArg<BigIntArg<'_>> {
    fn from(v: BigIntRef) -> Self {
        Self(Some(BigIntArg::OwnedRef(v)))
    }
}

impl<T: EncodeMixed> EncodeMixed for MaybeArg<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.0.encode_mixed(w);
    }
}

/// Flexible list input trait accepting `&[Item]`, `&Vec<Item>`, `Vec<Item>`,
/// `&ListRef<R>`, or `ListRef<R>` for any element type `Item` convertible to `ElemArg`.
pub trait IntoListArg<'a, ElemArg, RefElem> {
    fn encode_list_mixed(&self, w: &mut Writer<'_>);

    fn encode_list_arg(&self, w: &mut Writer<'_>) {
        w.arg_mixed();
        self.encode_list_mixed(w);
    }
}

impl<ElemArg, R> IntoListArg<'_, ElemArg, R> for ListRef<R> {
    fn encode_list_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_list_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<ElemArg, R> IntoListArg<'_, ElemArg, R> for &ListRef<R> {
    fn encode_list_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_list_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<'a, Item, ElemArg, R> IntoListArg<'a, ElemArg, R> for &'a [Item]
where
    &'a Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.count(self.len());
        for item in *self {
            let arg: ElemArg = item.into();
            arg.encode_mixed(w);
        }
    }
}

impl<'a, Item, ElemArg, R, const N: usize> IntoListArg<'a, ElemArg, R> for &'a [Item; N]
where
    &'a Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.count(N);
        for item in self.iter() {
            let arg: ElemArg = item.into();
            arg.encode_mixed(w);
        }
    }
}

impl<'a, Item, ElemArg, R> IntoListArg<'a, ElemArg, R> for &'a Vec<Item>
where
    &'a Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.count(self.len());
        for item in self.iter() {
            let arg: ElemArg = item.into();
            arg.encode_mixed(w);
        }
    }
}

impl<'a, Item, ElemArg, R> IntoListArg<'a, ElemArg, R> for Vec<Item>
where
    for<'b> &'b Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_mixed(&self, w: &mut Writer<'_>) {
        w.value_inline();
        w.count(self.len());
        for item in self {
            let arg: ElemArg = item.into();
            arg.encode_mixed(w);
        }
    }
}

/// Flexible map input trait accepting `&MapRef<K, R>`, `MapRef<K, R>`,
/// `HashMap`, `BTreeMap`, and `IndexMap` (owned or borrowed), with any
/// `K: EncodeMixed` key type (including non-`String` keys).
pub trait IntoMapArg<'a, K, ValArg, RefVal> {
    fn encode_map_mixed(&self, w: &mut Writer<'_>);

    fn encode_map_arg(&self, w: &mut Writer<'_>) {
        w.arg_mixed();
        self.encode_map_mixed(w);
    }
}

impl<K, ValArg, R> IntoMapArg<'_, K, ValArg, R> for MapRef<K, R> {
    fn encode_map_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_map_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

impl<K, ValArg, R> IntoMapArg<'_, K, ValArg, R> for &MapRef<K, R> {
    fn encode_map_mixed(&self, w: &mut Writer<'_>) {
        w.value_handle(self.inner.handle());
    }
    fn encode_map_arg(&self, w: &mut Writer<'_>) {
        w.arg_handle(self.inner.handle());
    }
}

macro_rules! impl_map_arg_for {
    ($map:ident) => {
        impl<'a, K, Item, ValArg, R> IntoMapArg<'a, K, ValArg, R> for &'a $map<K, Item>
        where
            K: EncodeMixed,
            &'a Item: Into<ValArg>,
            ValArg: EncodeMixed,
        {
            fn encode_map_mixed(&self, w: &mut Writer<'_>) {
                w.value_inline();
                w.count(self.len());
                for (k, v) in *self {
                    k.encode_mixed(w);
                    let arg: ValArg = v.into();
                    arg.encode_mixed(w);
                }
            }
        }

        impl<'a, K, Item, ValArg, R> IntoMapArg<'a, K, ValArg, R> for $map<K, Item>
        where
            K: EncodeMixed,
            for<'b> &'b Item: Into<ValArg>,
            ValArg: EncodeMixed,
        {
            fn encode_map_mixed(&self, w: &mut Writer<'_>) {
                w.value_inline();
                w.count(self.len());
                for (k, v) in self {
                    k.encode_mixed(w);
                    let arg: ValArg = v.into();
                    arg.encode_mixed(w);
                }
            }
        }
    };
}

impl_map_arg_for!(HashMap);
impl_map_arg_for!(BTreeMap);
impl_map_arg_for!(IndexMap);

// Allow `&&str` -> `StringArg` so `&["a", "b"][..]` works directly with `IntoListArg<'a, StringArg<'a>, StringRef>`!
impl<'a> From<&'a &'a str> for StringArg<'a> {
    fn from(v: &'a &'a str) -> Self {
        Self::Borrowed(*v)
    }
}
impl<'a> From<&'a &'a [u8]> for BytesArg<'a> {
    fn from(v: &'a &'a [u8]) -> Self {
        Self::Borrowed(*v)
    }
}

/// Thin wrapper so `&[i64]` / `&[f64]` / `&[bool]` work seamlessly with `IntoListArg` and `IntoMapArg`.
#[derive(Clone, Copy)]
pub struct ScalarArg<T>(pub T);

impl<T: Copy> From<T> for ScalarArg<T> {
    fn from(v: T) -> Self {
        Self(v)
    }
}
impl<T: Copy> From<&T> for ScalarArg<T> {
    fn from(v: &T) -> Self {
        Self(*v)
    }
}
impl<T: EncodeMixed> EncodeMixed for ScalarArg<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.0.encode_mixed(w);
    }
}

/// Also implement `Encode` for `BamlFunction` ref helper.
impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws> {
    pub(crate) fn library_target_ref(&self) -> Result<(&Handle, &Arc<Linked>), Error<Throws>> {
        self.library_target_parts()
    }
}
