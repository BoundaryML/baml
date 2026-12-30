//! Bridge3 live handle types (`ObjectHandle`, `ListRef`, `MapRef`, `BytesRef`,
//! `StringRef`, `BigIntRef`, `TupleRef`, `FutureRef`, `WeakRef`) and Format v7
//! flat slot encoding/decoding & SDK-side `.snapshot()` traits.
//!
//! No composite values ever cross the wire: every wire value is one flat slot
//! (scalar/leaf or live heap handle). Composite Rust inputs allocate temporary
//! heap handles via `Writer::alloc_temp_instance` / `Writer::alloc_temp_typed`
//! (automatically released when `Sent::pins` drops), and `.snapshot()` walks
//! live handles via flat bulk reads (`instance_fields`, `list_slice`,
//! `map_entries`, `tuple_elements`, `string_read_utf8`, `bytes_read_at`,
//! `bigint_to_words`) with cycle detection.

#![allow(unsafe_code)]

use std::{
    collections::{BTreeMap, HashMap, HashSet},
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
    library::{HandleWeakReleaseFn, Linked, TARGET_CALLABLE},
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
/// tables of the SDK instance that owns it.
#[derive(Clone)]
pub struct ObjectHandle {
    handle: Handle,
    linked: Arc<Linked>,
}

impl ObjectHandle {
    #[doc(hidden)]
    pub fn from_parts(handle: Handle, linked: Arc<Linked>) -> Self {
        Self { handle, linked }
    }

    pub(crate) fn from_raw(id: u64, linked: Arc<Linked>) -> Self {
        let handle = Handle::new(id, linked.load_id(), linked.release_fn());
        Self { handle, linked }
    }

    pub(crate) fn into_handle(self) -> Handle {
        self.handle
    }

    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    pub fn id(&self) -> u64 {
        self.handle.id()
    }

    #[doc(hidden)]
    pub fn linked(&self) -> &Arc<Linked> {
        &self.linked
    }

    /// Allocates a new BAML class instance by `type_id` from flat field slots.
    #[doc(hidden)]
    pub fn alloc(
        linked: &Arc<Linked>,
        type_id: u32,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, linked, encode_body)?;
        if let Err(e) = linked.ensure_reader_for_sent(&sent) {
            sent.undo();
            return Err(e);
        }
        let mut out_handle = 0u64;
        let rc = unsafe { (api.alloc)(type_id, buf.as_ptr(), buf.len(), &raw mut out_handle) };
        if rc != OK {
            sent.undo();
            return Err(linked.map_handle_error(rc, 0));
        }
        drop(sent.pins);
        Ok(Self::from_raw(out_handle, Arc::clone(linked)))
    }

    /// Allocates a BAML container (`list`, `map`, `tuple`, generic class) from flat slots.
    #[doc(hidden)]
    pub fn alloc_typed(
        linked: &Arc<Linked>,
        type_json: &str,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, linked, encode_body)?;
        if let Err(e) = linked.ensure_reader_for_sent(&sent) {
            sent.undo();
            return Err(e);
        }
        let mut out_handle = 0u64;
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

    /// Allocates a live BAML string directly from UTF-8 bytes via `baml_lib_string_alloc`.
    #[doc(hidden)]
    pub fn string_alloc(linked: &Arc<Linked>, s: &str) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let mut out_handle = 0u64;
        let rc = unsafe { (api.string_alloc)(s.as_ptr(), s.len(), &raw mut out_handle) };
        if rc != OK {
            return Err(linked.map_handle_error(rc, 0));
        }
        Ok(Self::from_raw(out_handle, Arc::clone(linked)))
    }

    /// Allocates a live BAML bytes buffer directly via `baml_lib_bytes_alloc`.
    #[doc(hidden)]
    pub fn bytes_alloc(linked: &Arc<Linked>, data: &[u8]) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let mut out_handle = 0u64;
        let rc = unsafe { (api.bytes_alloc)(data.as_ptr(), data.len(), &raw mut out_handle) };
        if rc != OK {
            return Err(linked.map_handle_error(rc, 0));
        }
        Ok(Self::from_raw(out_handle, Arc::clone(linked)))
    }

    pub fn retain(&self) -> Result<Self, HandleError> {
        let api = self.linked.api()?;
        let rc = unsafe { (api.handle_retain)(self.id()) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(Self::from_raw(self.id(), Arc::clone(&self.linked)))
    }

    pub fn kind(&self) -> Result<u8, HandleError> {
        let api = self.linked.api()?;
        let mut out = 0u8;
        let rc = unsafe { (api.handle_kind)(self.id(), &raw mut out) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(out)
    }

    pub fn type_id(&self) -> Result<Option<u32>, HandleError> {
        let api = self.linked.api()?;
        let mut out = u32::MAX;
        let rc = unsafe { (api.handle_type_id)(self.id(), &raw mut out) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok((out != u32::MAX).then_some(out))
    }

    pub fn same(&self, other: &Self) -> Result<bool, HandleError> {
        let api = self.linked.api()?;
        let mut out = 0u8;
        let rc = unsafe { (api.handle_same)(self.id(), other.id(), &raw mut out) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(out != 0)
    }

    pub fn repr(&self) -> Result<String, HandleError> {
        let api = self.linked.api()?;
        let bytes = run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.repr)(self.id(), out, cap, len, take_id)
        })?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub fn downgrade(&self) -> Result<WeakHandle, HandleError> {
        let api = self.linked.api()?;
        let mut weak_id = 0u64;
        let rc = unsafe { (api.handle_downgrade)(self.id(), &raw mut weak_id) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        Ok(WeakHandle::new(weak_id, Arc::clone(&self.linked)))
    }

    /// Reads all fields of a class instance in one FFI call as `u32 count + flat slots`.
    #[doc(hidden)]
    pub fn instance_fields_bytes(&self, expected_type_id: u32) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.instance_fields)(self.id(), expected_type_id, out, cap, len, take_id)
        })
    }

    /// Reads all tuple elements in one FFI call as `u32 count + flat slots`.
    #[doc(hidden)]
    pub fn tuple_elements_bytes(&self) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.tuple_elements)(self.id(), out, cap, len, take_id)
        })
    }

    /// Reads a slice `[start, end)` of list elements in one FFI call as `u32 count + flat slots`.
    #[doc(hidden)]
    pub fn list_slice_bytes(&self, start: u64, end: u64) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.list_slice)(self.id(), start, end, out, cap, len, take_id)
        })
    }

    /// Reads all map entries in one FFI call as `u32 count + (key_slot, val_slot)` pairs.
    #[doc(hidden)]
    pub fn map_entries_bytes(&self) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.map_entries)(self.id(), out, cap, len, take_id)
        })
    }

    /// Reads UTF-8 contents of a string handle.
    #[doc(hidden)]
    pub fn read_string_utf8(&self) -> Result<String, HandleError> {
        let api = self.linked.api()?;
        let bytes = run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.string_read_utf8)(self.id(), out, cap, len, take_id)
        })?;
        String::from_utf8(bytes).map_err(|e| HandleError::InvalidOperation {
            message: format!("invalid utf-8 in BAML string: {e}"),
        })
    }

    /// Reads all bytes of a bytes handle.
    #[doc(hidden)]
    pub fn read_bytes_all(&self) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        let mut len = 0u64;
        let rc = unsafe { (api.bytes_len)(self.id(), &raw mut len) };
        if rc != OK {
            return Err(self.linked.map_handle_error(rc, self.id()));
        }
        let n = usize::try_from(len).map_err(|_| HandleError::InvalidOperation {
            message: "bytes length overflow".to_string(),
        })?;
        let mut out = vec![0u8; n];
        let mut read = 0usize;
        if n > 0 {
            let rc = unsafe {
                (api.bytes_read_at)(self.id(), 0, out.as_mut_ptr(), out.len(), &raw mut read)
            };
            if rc != OK {
                return Err(self.linked.map_handle_error(rc, self.id()));
            }
            out.truncate(read.min(out.len()));
        }
        Ok(out)
    }

    /// Reads a bigint handle into a Rust `BigInt`.
    #[doc(hidden)]
    pub fn read_bigint(&self) -> Result<BigInt, HandleError> {
        let api = self.linked.api()?;
        let mut negative = 0u8;
        let bytes = run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.bigint_to_words)(self.id(), &raw mut negative, out, cap, len, take_id)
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

    /// Reads field `field_idx` of a class instance (verifying `expected_type_id`).
    #[doc(hidden)]
    pub fn field_get_bytes(
        &self,
        expected_type_id: u32,
        field_idx: u32,
    ) -> Result<Vec<u8>, HandleError> {
        let api = self.linked.api()?;
        run_staged_op(&self.linked, self.id(), |out, cap, len, take_id| unsafe {
            (api.field_get)(
                self.id(),
                expected_type_id,
                field_idx,
                out,
                cap,
                len,
                take_id,
            )
        })
    }

    /// Sets field `field_idx` of a class instance using a single flat Format v7 slot.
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
        if let Err(e) = self.linked.ensure_reader_for_sent(&sent) {
            sent.undo();
            return Err(e);
        }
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

    /// Reads field `field_idx`, holding a `host::Window` open across the C ABI call and decode.
    #[doc(hidden)]
    pub fn field_get_decoded<T>(
        &self,
        expected_type_id: u32,
        field_idx: u32,
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, Error> {
        let _window = super::host::Window::open();
        let bytes = self.field_get_bytes(expected_type_id, field_idx)?;
        let mut r = Reader::new(&bytes, &self.linked);
        let val = decode(&mut r)?;
        r.finish()?;
        Ok(val)
    }

    /// Helper for generated `FooRef::snapshot_with`: checks cycle set, fetches all
    /// fields via `baml_lib_instance_fields` (1 FFI call), and invokes `decode_fields`.
    #[doc(hidden)]
    pub fn snapshot_instance_with<V>(
        &self,
        expected_type_id: u32,
        visiting: &mut HashSet<u64>,
        decode_fields: impl FnOnce(&mut Reader<'_>, &mut HashSet<u64>) -> Result<V, Error>,
    ) -> Result<V, Error> {
        let id = self.id();
        if !visiting.insert(id) {
            return Err(cycle_error());
        }
        let res = (|| {
            let _window = super::host::Window::open();
            let bytes = self.instance_fields_bytes(expected_type_id)?;
            let mut r = Reader::new(&bytes, &self.linked);
            let _count = r.count()?;
            let val = decode_fields(&mut r, visiting)?;
            r.finish()?;
            Ok(val)
        })();
        visiting.remove(&id);
        res
    }
}

fn cycle_error() -> Error {
    Error::Handle(HandleError::Cycle {
        message: "cycle detected while snapshotting live handle graph".to_string(),
    })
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
            unsafe { release(self.id) };
        }
    }
}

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

    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn upgrade(&self) -> Result<Option<ObjectHandle>, HandleError> {
        const EMPTY: i32 = 2;
        let api = self.0.linked.api()?;
        let mut out_id = 0u64;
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

    pub fn upgrade(&self) -> Result<Option<T>, Error> {
        match self.inner.upgrade()? {
            Some(handle) => Ok(Some(T::from_object_handle(handle)?)),
            None => Ok(None),
        }
    }
}

// ───────────── Core Bridge3 Traits (Format v7 Flat Slots) ─────────────

pub trait RefObject: Sized + Clone + PartialEq + Eq + Hash {
    fn object_handle(&self) -> &ObjectHandle;
    fn from_object_handle(handle: ObjectHandle) -> Result<Self, DecodeError>;
    fn expected_handle_kind() -> u8;
    fn expected_type_name() -> Option<&'static str> {
        None
    }
    fn downgrade(&self) -> Result<WeakRef<Self>, HandleError> {
        Ok(WeakRef::new(self.object_handle().downgrade()?))
    }
    fn repr(&self) -> Result<String, HandleError> {
        self.object_handle().repr()
    }
}

/// Pure SDK-side snapshot traversal over live handles (with cycle detection).
pub trait SnapshotType {
    type Value;

    fn snapshot_with(&self, visiting: &mut HashSet<u64>) -> Result<Self::Value, Error>;

    fn snapshot_value(&self) -> Result<Self::Value, Error> {
        let mut visiting = HashSet::new();
        self.snapshot_with(&mut visiting)
    }
}

/// Decodes a value from one flat Format v7 slot.
pub trait DecodeRef: Sized {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
}

/// Encodes a value as one flat Format v7 slot (scalars/leaves inline; handles
/// as `slot_tag::HANDLE`; composite Rust values allocate temporary handles).
pub trait EncodeMixed {
    fn encode_mixed(&self, w: &mut Writer<'_>);
}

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

pub(crate) fn try_read_ref_handle_dynamic(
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

// ───────────── Primitive & Std Implementations ─────────────

impl SnapshotType for i64 {
    type Value = i64;
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<i64, Error> {
        Ok(*self)
    }
}
impl DecodeRef for i64 {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        i64::decode(r)
    }
}
impl EncodeMixed for i64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_int(*self);
    }
}
impl EncodeMixed for &i64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_int(**self);
    }
}

impl SnapshotType for f64 {
    type Value = f64;
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<f64, Error> {
        Ok(*self)
    }
}
impl DecodeRef for f64 {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        f64::decode(r)
    }
}
impl EncodeMixed for f64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_float(*self);
    }
}
impl EncodeMixed for &f64 {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_float(**self);
    }
}

impl SnapshotType for bool {
    type Value = bool;
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<bool, Error> {
        Ok(*self)
    }
}
impl DecodeRef for bool {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        bool::decode(r)
    }
}
impl EncodeMixed for bool {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bool(*self);
    }
}
impl EncodeMixed for &bool {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bool(**self);
    }
}

impl SnapshotType for () {
    type Value = ();
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<(), Error> {
        Ok(())
    }
}
impl DecodeRef for () {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        <()>::decode(r)
    }
}
impl EncodeMixed for () {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_null();
    }
}
impl EncodeMixed for &() {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_null();
    }
}

impl SnapshotType for HostValue {
    type Value = HostValue;
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<HostValue, Error> {
        Ok(self.clone())
    }
}
impl DecodeRef for HostValue {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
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
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<Value, Error> {
        Ok(self.clone())
    }
}
impl DecodeRef for Value {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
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
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<super::Json, Error> {
        Ok(self.clone())
    }
}
impl DecodeRef for super::Json {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        super::json::decode_json(r)
    }
}
impl EncodeMixed for super::Json {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        super::json::encode_json(self, w);
    }
}
impl EncodeMixed for &super::Json {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        super::json::encode_json(self, w);
    }
}

impl<T: SnapshotType> SnapshotType for Box<T> {
    type Value = Box<T::Value>;
    fn snapshot_with(&self, visiting: &mut HashSet<u64>) -> Result<Self::Value, Error> {
        (**self).snapshot_with(visiting).map(Box::new)
    }
}
impl<T: DecodeRef> DecodeRef for Box<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        T::decode_ref(r).map(Box::new)
    }
}
impl<T: EncodeMixed + ?Sized> EncodeMixed for Box<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        (**self).encode_mixed(w);
    }
}

impl SnapshotType for String {
    type Value = String;
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<String, Error> {
        Ok(self.clone())
    }
}
impl DecodeRef for String {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        String::decode(r)
    }
}

impl SnapshotType for BigInt {
    type Value = BigInt;
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<BigInt, Error> {
        Ok(self.clone())
    }
}
impl DecodeRef for BigInt {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        BigInt::decode(r)
    }
}

impl SnapshotType for Vec<u8> {
    type Value = Vec<u8>;
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<Vec<u8>, Error> {
        Ok(self.clone())
    }
}
impl DecodeRef for Vec<u8> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Vec::<u8>::decode(r)
    }
}

impl DecodeRef for super::HostCallable {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        <Self as super::codec::FromDynamic>::from_dynamic(r)?.ok_or(DecodeError::WrongType {
            expected: "baml.errors.HostCallable",
            got: "another tag",
        })
    }
}

impl<T: SnapshotType> SnapshotType for Option<T> {
    type Value = Option<T::Value>;
    fn snapshot_with(&self, visiting: &mut HashSet<u64>) -> Result<Option<T::Value>, Error> {
        self.as_ref().map(|v| v.snapshot_with(visiting)).transpose()
    }
}
impl<T: DecodeRef> DecodeRef for Option<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let pos = r.position();
        if r.u8()? == tag::NULL {
            return Ok(None);
        }
        r.seek(pos);
        Ok(Some(T::decode_ref(r)?))
    }
}
impl<T: EncodeMixed> EncodeMixed for Option<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        match self {
            Some(v) => v.encode_mixed(w),
            None => w.slot_null(),
        }
    }
}

// ───────────── StringRef & StringArg ─────────────

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct StringRef(ObjectHandle);

impl StringRef {
    #[doc(hidden)]
    pub fn alloc_in(linked: &Arc<Linked>, value: &str) -> Result<Self, HandleError> {
        Ok(Self(ObjectHandle::string_alloc(linked, value)?))
    }

    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.0.linked.api()?;
        let mut out = 0u64;
        let rc = unsafe { (api.string_len)(self.0.id(), &raw mut out) };
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "string length overflow".to_string(),
        })
    }

    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    pub fn snapshot(&self) -> Result<String, HandleError> {
        self.0.read_string_utf8()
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
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<String, Error> {
        Ok(self.snapshot()?)
    }
}
impl DecodeRef for StringRef {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::STRING)?;
        Ok(Self(handle))
    }
}
impl EncodeMixed for StringRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl EncodeMixed for &StringRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl EncodeMixed for str {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl EncodeMixed for &str {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl EncodeMixed for String {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl EncodeMixed for &String {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl EncodeDynamic for StringRef {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl FromDynamic for StringRef {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(try_read_ref_handle_dynamic(r, handle_kind::STRING)?.map(Self))
    }
}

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
            Self::Borrowed(s) => w.slot_string(s),
            Self::Owned(s) => w.slot_string(s),
            Self::Ref(r) => w.slot_handle(r.0.handle()),
            Self::OwnedRef(r) => w.slot_handle(r.0.handle()),
        }
    }
}

// ───────────── BytesRef & BytesArg ─────────────

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BytesRef(ObjectHandle);

impl BytesRef {
    #[doc(hidden)]
    pub fn alloc_in(linked: &Arc<Linked>, data: &[u8]) -> Result<Self, HandleError> {
        Ok(Self(ObjectHandle::bytes_alloc(linked, data)?))
    }

    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.0.linked.api()?;
        let mut out = 0u64;
        let rc = unsafe { (api.bytes_len)(self.0.id(), &raw mut out) };
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "bytes length overflow".to_string(),
        })
    }

    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    pub fn read_at(&self, offset: usize, len: usize) -> Result<Vec<u8>, HandleError> {
        let api = self.0.linked.api()?;
        let mut out = vec![0u8; len];
        let mut read = 0usize;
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

    pub fn write_at(&self, offset: usize, data: &[u8]) -> Result<(), HandleError> {
        let api = self.0.linked.api()?;
        let rc =
            unsafe { (api.bytes_write_at)(self.0.id(), offset as u64, data.as_ptr(), data.len()) };
        if rc != OK {
            return Err(self.0.linked.map_handle_error(rc, self.0.id()));
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Result<Vec<u8>, Error> {
        Ok(self.0.read_bytes_all()?)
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
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<Vec<u8>, Error> {
        self.snapshot()
    }
}
impl DecodeRef for BytesRef {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::BYTES)?;
        Ok(Self(handle))
    }
}
impl EncodeMixed for BytesRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl EncodeMixed for &BytesRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl EncodeMixed for [u8] {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl EncodeMixed for &[u8] {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl EncodeMixed for Vec<u8> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl EncodeMixed for &Vec<u8> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl EncodeDynamic for BytesRef {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl FromDynamic for BytesRef {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(try_read_ref_handle_dynamic(r, handle_kind::BYTES)?.map(Self))
    }
}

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
            Self::Borrowed(b) => w.slot_bytes(b),
            Self::Owned(b) => w.slot_bytes(b),
            Self::Ref(r) => w.slot_handle(r.0.handle()),
            Self::OwnedRef(r) => w.slot_handle(r.0.handle()),
        }
    }
}

// ───────────── BigIntRef & BigIntArg ─────────────

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct BigIntRef(ObjectHandle);

impl BigIntRef {
    #[doc(hidden)]
    pub fn alloc_in(linked: &Arc<Linked>, value: &BigInt) -> Result<Self, HandleError> {
        let api = linked.api()?;
        let (sign, mag) = value.to_bytes_le();
        let neg = u8::from(sign == Sign::Minus);
        let mag_slice: &[u8] = if sign == Sign::NoSign { &[] } else { &mag };
        let mut out_handle = 0u64;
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

    pub fn snapshot(&self) -> Result<BigInt, HandleError> {
        self.0.read_bigint()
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
    fn snapshot_with(&self, _: &mut HashSet<u64>) -> Result<BigInt, Error> {
        Ok(self.snapshot()?)
    }
}
impl DecodeRef for BigIntRef {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::BIGINT)?;
        Ok(Self(handle))
    }
}
impl EncodeMixed for BigIntRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl EncodeMixed for &BigIntRef {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl EncodeMixed for BigInt {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bigint(self);
    }
}
impl EncodeMixed for &BigInt {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_bigint(self);
    }
}
impl EncodeDynamic for BigIntRef {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.0.handle());
    }
}
impl FromDynamic for BigIntRef {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(try_read_ref_handle_dynamic(r, handle_kind::BIGINT)?.map(Self))
    }
}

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
            Self::Borrowed(b) => w.slot_bigint(b),
            Self::Owned(b) => w.slot_bigint(b),
            Self::Ref(r) => w.slot_handle(r.0.handle()),
            Self::OwnedRef(r) => w.slot_handle(r.0.handle()),
        }
    }
}

// ───────────── ListRef<T> ─────────────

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
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.inner.linked.api()?;
        let mut out = 0u64;
        let rc = unsafe { (api.list_len)(self.inner.id(), &raw mut out) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "list length overflow".to_string(),
        })
    }

    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    pub fn set(&self, index: usize, value: impl EncodeMixed) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_mixed(w))?;
        if let Err(e) = self.inner.linked.ensure_reader_for_sent(&sent) {
            sent.undo();
            return Err(e);
        }
        let rc = unsafe { (api.list_set)(self.inner.id(), index as u64, buf.as_ptr(), buf.len()) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    pub fn insert(&self, index: usize, value: impl EncodeMixed) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_mixed(w))?;
        if let Err(e) = self.inner.linked.ensure_reader_for_sent(&sent) {
            sent.undo();
            return Err(e);
        }
        let rc =
            unsafe { (api.list_insert)(self.inner.id(), index as u64, buf.as_ptr(), buf.len()) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    pub fn push(&self, value: impl EncodeMixed) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_mixed(w))?;
        if let Err(e) = self.inner.linked.ensure_reader_for_sent(&sent) {
            sent.undo();
            return Err(e);
        }
        let rc = unsafe { (api.list_push)(self.inner.id(), buf.as_ptr(), buf.len()) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(())
    }

    pub fn clear(&self) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let rc = unsafe { (api.list_clear)(self.inner.id()) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        Ok(())
    }
}

impl<T: DecodeRef> ListRef<T> {
    pub fn get(&self, index: usize) -> Result<T, Error> {
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| unsafe {
                (api.list_get)(self.inner.id(), index as u64, out, cap, len, take_id)
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = T::decode_ref(&mut r)?;
        r.finish()?;
        Ok(v)
    }

    pub fn pop(&self) -> Result<Option<T>, Error> {
        const EMPTY: i32 = 2;
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let mut stack = [0u8; SMALL_BUF];
        let mut out_len = 0usize;
        let mut take_id = 0u64;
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
        let v = T::decode_ref(&mut r)?;
        r.finish()?;
        Ok(Some(v))
    }

    pub fn remove(&self, index: usize) -> Result<T, Error> {
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| unsafe {
                (api.list_remove)(self.inner.id(), index as u64, out, cap, len, take_id)
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = T::decode_ref(&mut r)?;
        r.finish()?;
        Ok(v)
    }

    pub fn slice(&self, start: usize, end: usize) -> Result<Vec<T>, Error> {
        let _window = super::host::Window::open();
        let bytes = self.inner.list_slice_bytes(start as u64, end as u64)?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let count = r.count()?;
        let mut items = Vec::with_capacity(r.capacity(count));
        for _ in 0..count {
            items.push(T::decode_ref(&mut r)?);
        }
        r.finish()?;
        Ok(items)
    }
}

impl<T: DecodeRef + SnapshotType> ListRef<T> {
    pub fn snapshot(&self) -> Result<Vec<T::Value>, Error> {
        self.snapshot_value()
    }
}

impl<T: DecodeRef + SnapshotType> SnapshotType for ListRef<T> {
    type Value = Vec<T::Value>;
    fn snapshot_with(&self, visiting: &mut HashSet<u64>) -> Result<Vec<T::Value>, Error> {
        let id = self.inner.id();
        if !visiting.insert(id) {
            return Err(cycle_error());
        }
        let res = (|| {
            let items = self.slice(0, usize::MAX)?;
            let mut out = Vec::with_capacity(items.len());
            for item in &items {
                out.push(item.snapshot_with(visiting)?);
            }
            Ok(out)
        })();
        visiting.remove(&id);
        res
    }
}

impl<T: DecodeRef> DecodeRef for ListRef<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::LIST)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}
impl<T> EncodeMixed for ListRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T> EncodeMixed for &ListRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T> EncodeDynamic for ListRef<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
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

pub trait DecodeMapKey: Sized + Eq + Hash {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
}

impl DecodeMapKey for String {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        String::decode(r)
    }
}
impl DecodeMapKey for i64 {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        i64::decode(r)
    }
}
impl DecodeMapKey for bool {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        bool::decode(r)
    }
}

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
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.inner.linked.api()?;
        let mut out = 0u64;
        let rc = unsafe { (api.map_len)(self.inner.id(), &raw mut out) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "map length overflow".to_string(),
        })
    }

    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    pub fn contains_key(&self, key: impl MapKeyInput<K>) -> Result<bool, HandleError> {
        let api = self.inner.linked.api()?;
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_mixed(w))?;
        let mut present = 0u8;
        let rc =
            unsafe { (api.map_has)(self.inner.id(), kbuf.as_ptr(), kbuf.len(), &raw mut present) };
        if rc != OK {
            sent.undo();
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        drop(sent.pins);
        Ok(present != 0)
    }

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

    pub fn clear(&self) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let rc = unsafe { (api.map_clear)(self.inner.id()) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        Ok(())
    }
}

impl<K, V: DecodeRef> MapRef<K, V> {
    pub fn get(&self, key: impl MapKeyInput<K>) -> Result<Option<V>, Error> {
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_mixed(w))?;
        let mut present = 0u8;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| unsafe {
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
            },
        );
        drop(sent.pins);
        let bytes = bytes?;
        if present == 0 {
            return Ok(None);
        }
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = V::decode_ref(&mut r)?;
        r.finish()?;
        Ok(Some(v))
    }

    pub fn delete(&self, key: impl MapKeyInput<K>) -> Result<Option<V>, Error> {
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_mixed(w))?;
        let mut present = 0u8;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| unsafe {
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
            },
        );
        drop(sent.pins);
        let bytes = bytes?;
        if present == 0 {
            return Ok(None);
        }
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = V::decode_ref(&mut r)?;
        r.finish()?;
        Ok(Some(v))
    }
}

impl<K: DecodeMapKey, V> MapRef<K, V> {
    pub fn keys(&self) -> Result<Vec<K>, Error> {
        let api = self.inner.linked.api()?;
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| unsafe {
                (api.map_keys)(self.inner.id(), out, cap, len, take_id)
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
    pub fn entries(&self) -> Result<Vec<(K, V)>, Error> {
        let _window = super::host::Window::open();
        let bytes = self.inner.map_entries_bytes()?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let count = r.count()?;
        let mut out = Vec::with_capacity(r.capacity(count));
        for _ in 0..count {
            let k = K::decode_map_key(&mut r)?;
            let v = V::decode_ref(&mut r)?;
            out.push((k, v));
        }
        r.finish()?;
        Ok(out)
    }
}

impl<K: DecodeMapKey, V: DecodeRef + SnapshotType> MapRef<K, V> {
    pub fn snapshot(&self) -> Result<Map<K, V::Value>, Error> {
        self.snapshot_value()
    }
}

impl<K: DecodeMapKey, V: DecodeRef + SnapshotType> SnapshotType for MapRef<K, V> {
    type Value = Map<K, V::Value>;
    fn snapshot_with(&self, visiting: &mut HashSet<u64>) -> Result<Map<K, V::Value>, Error> {
        let id = self.inner.id();
        if !visiting.insert(id) {
            return Err(cycle_error());
        }
        let res = (|| {
            let entries = self.entries()?;
            let mut out = Map::with_capacity(entries.len());
            for (k, v) in entries {
                let sv = v.snapshot_with(visiting)?;
                out.insert(k, sv);
            }
            Ok(out)
        })();
        visiting.remove(&id);
        res
    }
}

impl<K, V> DecodeRef for MapRef<K, V> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::MAP)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}
impl<K, V> EncodeMixed for MapRef<K, V> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<K, V> EncodeMixed for &MapRef<K, V> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<K, V> EncodeDynamic for MapRef<K, V> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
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
    pub fn len(&self) -> Result<usize, HandleError> {
        let api = self.inner.linked.api()?;
        let mut out = 0u64;
        let rc = unsafe { (api.tuple_len)(self.inner.id(), &raw mut out) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        usize::try_from(out).map_err(|_| HandleError::InvalidOperation {
            message: "tuple length overflow".to_string(),
        })
    }

    pub fn is_empty(&self) -> Result<bool, HandleError> {
        Ok(self.len()? == 0)
    }

    fn get_at<E: DecodeRef>(&self, index: usize) -> Result<E, Error> {
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let bytes = run_staged_op(
            &self.inner.linked,
            self.inner.id(),
            |out, cap, len, take_id| unsafe {
                (api.tuple_get)(self.inner.id(), index as u64, out, cap, len, take_id)
            },
        )?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let v = E::decode_ref(&mut r)?;
        r.finish()?;
        Ok(v)
    }
}

impl<T> DecodeRef for TupleRef<T> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::TUPLE)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}
impl<T> EncodeMixed for TupleRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T> EncodeMixed for &TupleRef<T> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T> EncodeDynamic for TupleRef<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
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
    ($n:expr; $($t:ident $v:ident $idx:tt $getter:ident),+) => {
        impl<$($t: DecodeRef),+> TupleRef<($($t,)+)> {
            $(
                pub fn $getter(&self) -> Result<$t, Error> {
                    self.get_at::<$t>($idx)
                }
            )+
        }

        impl<$($t: DecodeRef + SnapshotType),+> TupleRef<($($t,)+)> {
            pub fn snapshot(&self) -> Result<($($t::Value,)+), Error> {
                self.snapshot_value()
            }
        }

        impl<$($t: DecodeRef + SnapshotType),+> SnapshotType for TupleRef<($($t,)+)> {
            type Value = ($($t::Value,)+);
            fn snapshot_with(&self, visiting: &mut HashSet<u64>) -> Result<Self::Value, Error> {
                let id = self.inner.id();
                if !visiting.insert(id) {
                    return Err(cycle_error());
                }
                let res = (|| {
                    let _window = super::host::Window::open();
                    let bytes = self.inner.tuple_elements_bytes()?;
                    let mut r = Reader::new(&bytes, &self.inner.linked);
                    let count = r.count()?;
                    if count != $n {
                        return Err(Error::Decode(DecodeError::WrongType {
                            expected: "matching tuple arity",
                            got: "different tuple arity",
                        }));
                    }
                    $(let $v = $t::decode_ref(&mut r)?;)+
                    r.finish()?;
                    Ok(($($v.snapshot_with(visiting)?,)+))
                })();
                visiting.remove(&id);
                res
            }
        }
    };
}

impl_tuple_ref!(1; A a 0 get_0);
impl_tuple_ref!(2; A a 0 get_0, B b 1 get_1);
impl_tuple_ref!(3; A a 0 get_0, B b 1 get_1, C c 2 get_2);
impl_tuple_ref!(4; A a 0 get_0, B b 1 get_1, C c 2 get_2, D d 3 get_3);
impl_tuple_ref!(5; A a 0 get_0, B b 1 get_1, C c 2 get_2, D d 3 get_3, E e 4 get_4);
impl_tuple_ref!(6; A a 0 get_0, B b 1 get_1, C c 2 get_2, D d 3 get_3, E e 4 get_4, F f 5 get_5);
impl_tuple_ref!(7; A a 0 get_0, B b 1 get_1, C c 2 get_2, D d 3 get_3, E e 4 get_4, F f 5 get_5, G g 6 get_6);
impl_tuple_ref!(8; A a 0 get_0, B b 1 get_1, C c 2 get_2, D d 3 get_3, E e 4 get_4, F f 5 get_5, G g 6 get_6, H h 7 get_7);

// ───────────── FutureRef<T, E> ─────────────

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
    pub fn cancel(&self) -> Result<bool, HandleError> {
        let api = self.inner.linked.api()?;
        let mut cancelled = 0u8;
        let rc = unsafe { (api.future_cancel)(self.inner.id(), &raw mut cancelled) };
        if rc != OK {
            return Err(self.inner.linked.map_handle_error(rc, self.inner.id()));
        }
        Ok(cancelled != 0)
    }
}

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
    pub fn await_with_timeout(self, timeout_ms: u64) -> FutureAwait<T, E> {
        let linked = Arc::clone(&self.inner.linked);
        let handle = self.inner.handle.clone();
        FutureAwait {
            fut: Box::pin(async move {
                super::library::await_future_ref(
                    linked,
                    handle,
                    timeout_ms,
                    T::decode_ref,
                    E::from_dynamic,
                )
                .await
            }),
        }
    }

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
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::FUTURE)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}
impl<T, E> EncodeMixed for FutureRef<T, E> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T, E> EncodeMixed for &FutureRef<T, E> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T, E> EncodeDynamic for FutureRef<T, E> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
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

// ───────────── FnRef (BamlFunction) ─────────────

pub type FnRef<Args, Ret, Throws = Infallible> = BamlFunction<Args, Ret, Throws>;

impl<Args, Ret, Throws> DecodeRef for BamlFunction<Args, Ret, Throws> {
    fn decode_ref(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::FUNCTION)?;
        Ok(Self::from_library_parts(
            handle.into_handle(),
            r.linked_arc(),
        ))
    }
}
impl<Args, Ret, Throws> EncodeMixed for BamlFunction<Args, Ret, Throws> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
}
impl<Args, Ret, Throws> EncodeMixed for &BamlFunction<Args, Ret, Throws> {
    fn encode_mixed(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws>
where
    Args: super::FunctionArgs,
    Ret: DecodeRef,
    Throws: FromDynamic,
{
    pub async fn call_ref(&self, args: Args) -> Result<Ret, Error<Throws>> {
        self.call_ref_with_options(args, CallOptions::default())
            .await
    }

    pub async fn call_ref_with_options(
        &self,
        args: Args,
        options: impl Into<CallOptions>,
    ) -> Result<Ret, Error<Throws>> {
        let (handle, linked) = self.library_target_ref()?;
        super::library::call_target(
            Arc::clone(linked),
            TARGET_CALLABLE,
            handle.id(),
            Some(handle.clone()),
            options.into(),
            |w| {
                w.count(Args::ARITY);
                args.encode_args(w);
                Ok(())
            },
            Ret::decode_ref,
            Throws::from_dynamic,
        )
        .await
    }

    pub fn call_ref_sync(&self, args: Args) -> Result<Ret, Error<Throws>> {
        self.call_ref_sync_with_options(args, CallOptions::default())
    }

    pub fn call_ref_sync_with_options(
        &self,
        args: Args,
        options: impl Into<CallOptions>,
    ) -> Result<Ret, Error<Throws>> {
        let (handle, linked) = self.library_target_ref()?;
        super::library::call_target_sync(
            linked,
            TARGET_CALLABLE,
            handle.id(),
            Some(handle.clone()),
            options.into(),
            |w| {
                w.count(Args::ARITY);
                args.encode_args(w);
                Ok(())
            },
            Ret::decode_ref,
            Throws::from_dynamic,
        )
    }
}

// ───────────── Ergonomic Input Wrappers (MaybeArg, IntoListArg, IntoMapArg) ─────────────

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

/// Flexible list input trait: `ListRef<R>` writes `slot_handle` directly (zero
/// allocation); Rust slices/Vecs allocate a temporary list handle via
/// `Writer::alloc_temp_typed(type_json, ...)`.
pub trait IntoListArg<'a, ElemArg, RefElem> {
    fn encode_list_slot(&self, type_json: &str, w: &mut Writer<'_>);
}

impl<ElemArg, R> IntoListArg<'_, ElemArg, R> for ListRef<R> {
    fn encode_list_slot(&self, _type_json: &str, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<ElemArg, R> IntoListArg<'_, ElemArg, R> for &ListRef<R> {
    fn encode_list_slot(&self, _type_json: &str, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<'a, Item, ElemArg, R> IntoListArg<'a, ElemArg, R> for &'a [Item]
where
    &'a Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_slot(&self, type_json: &str, w: &mut Writer<'_>) {
        w.alloc_temp_typed(type_json, |w| {
            w.count(self.len());
            for item in *self {
                let arg: ElemArg = item.into();
                arg.encode_mixed(w);
            }
        });
    }
}
impl<'a, Item, ElemArg, R, const N: usize> IntoListArg<'a, ElemArg, R> for &'a [Item; N]
where
    &'a Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_slot(&self, type_json: &str, w: &mut Writer<'_>) {
        w.alloc_temp_typed(type_json, |w| {
            w.count(N);
            for item in self.iter() {
                let arg: ElemArg = item.into();
                arg.encode_mixed(w);
            }
        });
    }
}
impl<'a, Item, ElemArg, R> IntoListArg<'a, ElemArg, R> for &'a Vec<Item>
where
    &'a Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_slot(&self, type_json: &str, w: &mut Writer<'_>) {
        w.alloc_temp_typed(type_json, |w| {
            w.count(self.len());
            for item in self.iter() {
                let arg: ElemArg = item.into();
                arg.encode_mixed(w);
            }
        });
    }
}
impl<'a, Item, ElemArg, R> IntoListArg<'a, ElemArg, R> for Vec<Item>
where
    for<'b> &'b Item: Into<ElemArg>,
    ElemArg: EncodeMixed,
{
    fn encode_list_slot(&self, type_json: &str, w: &mut Writer<'_>) {
        w.alloc_temp_typed(type_json, |w| {
            w.count(self.len());
            for item in self {
                let arg: ElemArg = item.into();
                arg.encode_mixed(w);
            }
        });
    }
}

/// Flexible map input trait: `MapRef<K, R>` writes `slot_handle` directly (zero
/// allocation); Rust maps allocate a temporary map handle via
/// `Writer::alloc_temp_typed(type_json, ...)`.
pub trait IntoMapArg<'a, K, ValArg, RefVal> {
    fn encode_map_slot(&self, type_json: &str, w: &mut Writer<'_>);
}

impl<K, ValArg, R> IntoMapArg<'_, K, ValArg, R> for MapRef<K, R> {
    fn encode_map_slot(&self, _type_json: &str, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<K, ValArg, R> IntoMapArg<'_, K, ValArg, R> for &MapRef<K, R> {
    fn encode_map_slot(&self, _type_json: &str, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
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
            fn encode_map_slot(&self, type_json: &str, w: &mut Writer<'_>) {
                w.alloc_temp_typed(type_json, |w| {
                    w.count(self.len());
                    for (k, v) in *self {
                        k.encode_mixed(w);
                        let arg: ValArg = v.into();
                        arg.encode_mixed(w);
                    }
                });
            }
        }

        impl<'a, K, Item, ValArg, R> IntoMapArg<'a, K, ValArg, R> for $map<K, Item>
        where
            K: EncodeMixed,
            for<'b> &'b Item: Into<ValArg>,
            ValArg: EncodeMixed,
        {
            fn encode_map_slot(&self, type_json: &str, w: &mut Writer<'_>) {
                w.alloc_temp_typed(type_json, |w| {
                    w.count(self.len());
                    for (k, v) in self {
                        k.encode_mixed(w);
                        let arg: ValArg = v.into();
                        arg.encode_mixed(w);
                    }
                });
            }
        }
    };
}

impl_map_arg_for!(HashMap);
impl_map_arg_for!(BTreeMap);
impl_map_arg_for!(IndexMap);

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

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws> {
    pub(crate) fn library_target_ref(&self) -> Result<(&Handle, &Arc<Linked>), Error<Throws>> {
        self.library_target_parts()
    }
}
