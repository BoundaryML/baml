//! Bridge3 live handle types (`ObjectHandle`, `ListRef`, `MapRef`, `TupleRef`,
//! `FutureRef`, `FnRef`, `WeakRef`) and Format v7 flat slot traits
//! (`SlotInput`, `RefObject`, `DecodeMapKey`).
//!
//! Format v7 is strictly flat and handle-only: scalars and leaf values
//! (`null`, `bool`, `int`, `float`, `string`, `bytes`, `bigint`, `enum`) cross
//! inline in both directions, while composite/stateful heap objects
//! (`Instance`, `List`, `Map`, `Tuple`, `Opaque`, `Function`, `Future`) cross
//! exclusively as live heap handles with no implicit temp-handle auto-allocation.

#![allow(unsafe_code)]

use std::{
    convert::Infallible,
    fmt,
    future::{Future, IntoFuture},
    hash::{Hash, Hasher},
    marker::PhantomData,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use num_bigint::BigInt;

use super::{
    BamlFunction, CallOptions, DecodeError, Error, Handle, HandleError, Reader, Writer,
    codec::{BamlType, Decode, Encode, EncodeDynamic, FromDynamic},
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
    pub const TUPLE: u8 = 6;
}

const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
const SMALL_BUF: usize = 4096;

/// Shared core handle carrying a live [`Handle`] plus the `Linked` runtime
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

/// Encodes a value into one flat Format v7 wire slot for target type `T`.
///
/// Implemented for `T` and `&T` whenever `T: Encode`, plus ergonomic inline
/// leaf slices (`&str`/`str` for `String`, `&[u8]`/`[u8]`/`&[u8; N]` for
/// `Vec<u8>`) and `Option<&T>` / `Option<&str>` / `Option<&[u8]>` for
/// `Option<T>`. No implicit container auto-allocation is ever performed.
pub trait SlotInput<T> {
    fn encode_slot(&self, w: &mut Writer<'_>);
}

impl<T: Encode> SlotInput<T> for T {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
}
impl<T: Encode> SlotInput<T> for &T {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        (**self).encode(w);
    }
}
impl SlotInput<String> for str {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl SlotInput<String> for &str {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl SlotInput<Vec<u8>> for [u8] {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl SlotInput<Vec<u8>> for &[u8] {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl<const N: usize> SlotInput<Vec<u8>> for [u8; N] {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl<const N: usize> SlotInput<Vec<u8>> for &[u8; N] {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self.as_slice());
    }
}
impl<T: Encode> SlotInput<Option<T>> for Option<&T> {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        match self {
            Some(v) => v.encode(w),
            None => w.slot_null(),
        }
    }
}
impl SlotInput<Option<String>> for Option<&str> {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        match self {
            Some(s) => w.slot_string(s),
            None => w.slot_null(),
        }
    }
}
impl SlotInput<Option<Vec<u8>>> for Option<&[u8]> {
    #[inline]
    fn encode_slot(&self, w: &mut Writer<'_>) {
        match self {
            Some(b) => w.slot_bytes(b),
            None => w.slot_null(),
        }
    }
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

impl<T: BamlType> ListRef<T> {
    #[doc(hidden)]
    pub fn alloc_in<I, Item>(linked: &Arc<Linked>, items: I) -> Result<Self, HandleError>
    where
        I: IntoIterator<Item = Item>,
        Item: SlotInput<T>,
    {
        let items: Vec<Item> = items.into_iter().collect();
        let tj = serde_json::json!({ "kind": "list", "of": T::baml_type() }).to_string();
        let handle = ObjectHandle::alloc_typed(linked, &tj, |w| {
            w.count(items.len());
            for item in &items {
                item.encode_slot(w);
            }
        })?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }

    #[doc(hidden)]
    pub fn alloc_empty_in(linked: &Arc<Linked>) -> Result<Self, HandleError> {
        let tj = serde_json::json!({ "kind": "list", "of": T::baml_type() }).to_string();
        let handle = ObjectHandle::alloc_typed(linked, &tj, |w| {
            w.count(0);
        })?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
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

    #[allow(clippy::needless_pass_by_value)]
    pub fn set(&self, index: usize, value: impl SlotInput<T>) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_slot(w))?;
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

    #[allow(clippy::needless_pass_by_value)]
    pub fn insert(&self, index: usize, value: impl SlotInput<T>) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_slot(w))?;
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

    #[allow(clippy::needless_pass_by_value)]
    pub fn push(&self, value: impl SlotInput<T>) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut buf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut buf, &self.inner.linked, |w| value.encode_slot(w))?;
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

impl<T: Decode> ListRef<T> {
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
        let v = T::decode(&mut r)?;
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
        let v = T::decode(&mut r)?;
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
        let v = T::decode(&mut r)?;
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
            items.push(T::decode(&mut r)?);
        }
        r.finish()?;
        Ok(items)
    }
}

impl<T: BamlType> BamlType for ListRef<T> {
    fn baml_type() -> serde_json::Value {
        serde_json::json!({ "kind": "list", "of": T::baml_type() })
    }
}
impl<T> Encode for ListRef<T> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T> Decode for ListRef<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::LIST)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}
impl<T> EncodeDynamic for ListRef<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
fn release_unadopted_slot_handle(linked: &Arc<Linked>, bytes: &[u8]) {
    if bytes.first() == Some(&tag::REF_HANDLE)
        && bytes.len() >= 9
        && let Ok(raw) = <[u8; 8]>::try_from(&bytes[1..9])
    {
        let hid = u64::from_le_bytes(raw);
        if hid != 0
            && let Ok(api) = linked.api()
        {
            unsafe {
                (api.release)(hid);
            }
        }
    }
}

fn slot_matches_dynamic<E: FromDynamic>(
    linked: &Arc<Linked>,
    bytes: &[u8],
) -> Result<bool, DecodeError> {
    let mut er = Reader::new(bytes, linked);
    match E::from_dynamic(&mut er) {
        Ok(Some(_)) => Ok(er.finish().is_ok()),
        Ok(None) => {
            release_unadopted_slot_handle(linked, bytes);
            Ok(false)
        }
        Err(e) => {
            release_unadopted_slot_handle(linked, bytes);
            Err(e)
        }
    }
}

impl<T: FromDynamic> FromDynamic for ListRef<T> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        const RC_ERR_TYPE_MISMATCH: i32 = -5;
        const RC_ERR_INDEX_OUT_OF_BOUNDS: i32 = -6;
        let pos = r.position();
        if r.u8()? == tag::REF_HANDLE {
            let id_pos = r.position();
            let id = r.u64()?;
            let kind = r.u8()?;
            let _type_id = r.u32()?;
            if kind == handle_kind::LIST {
                let linked = r.linked_arc();
                if let Ok(api) = linked.api() {
                    // Probe runtime element type via non-mutating out-of-bounds
                    // `list_set(id, u64::MAX, probe)`: `list_set` validates
                    // element type BEFORE bounds checking, returning OOB (3) on
                    // match and TYPE_MISMATCH (4) on mismatch.
                    let null_slot = [tag::NULL];
                    let null_rc = unsafe {
                        (api.list_set)(id, u64::MAX, null_slot.as_ptr(), null_slot.len())
                    };
                    let null_ok = if T::ACCEPTS_NULL {
                        null_rc != RC_ERR_TYPE_MISMATCH
                    } else {
                        null_rc != RC_ERR_INDEX_OUT_OF_BOUNDS
                    };
                    let probe_ok = if let Some(probe) = T::probe_slot() {
                        let prc =
                            unsafe { (api.list_set)(id, u64::MAX, probe.as_ptr(), probe.len()) };
                        prc != RC_ERR_TYPE_MISMATCH
                    } else {
                        true
                    };
                    if null_ok && probe_ok {
                        let mut len = 0u64;
                        let rc = unsafe { (api.list_len)(id, &raw mut len) };
                        if rc == OK {
                            let mut all_ok = true;
                            for idx in 0..len {
                                let Ok(bytes) = run_staged_op(
                                    &linked,
                                    id,
                                    |out, cap, out_len, take_id| unsafe {
                                        (api.list_get)(id, idx, out, cap, out_len, take_id)
                                    },
                                ) else {
                                    all_ok = false;
                                    break;
                                };
                                match slot_matches_dynamic::<T>(&linked, &bytes) {
                                    Ok(true) => {}
                                    Ok(false) => {
                                        all_ok = false;
                                        break;
                                    }
                                    Err(e) => {
                                        unsafe {
                                            (api.release)(id);
                                        }
                                        return Err(e);
                                    }
                                }
                            }
                            if all_ok {
                                let handle = r.adopt_handle(id_pos, id)?;
                                return Ok(Some(Self {
                                    inner: ObjectHandle::from_parts(handle, linked),
                                    _marker: PhantomData,
                                }));
                            }
                        }
                    }
                }
            }
        }
        r.seek(pos);
        Ok(None)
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
impl DecodeMapKey for BigInt {
    fn decode_map_key(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        BigInt::decode(r)
    }
}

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

impl<K: BamlType, V: BamlType> MapRef<K, V> {
    #[doc(hidden)]
    pub fn alloc_in<I, KI, VI>(linked: &Arc<Linked>, entries: I) -> Result<Self, HandleError>
    where
        I: IntoIterator<Item = (KI, VI)>,
        KI: SlotInput<K>,
        VI: SlotInput<V>,
    {
        let entries: Vec<(KI, VI)> = entries.into_iter().collect();
        let tj = serde_json::json!({
            "kind": "map",
            "key": K::baml_type(),
            "value": V::baml_type(),
        })
        .to_string();
        let handle = ObjectHandle::alloc_typed(linked, &tj, |w| {
            w.count(entries.len());
            for (k, v) in &entries {
                k.encode_slot(w);
                v.encode_slot(w);
            }
        })?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }

    #[doc(hidden)]
    pub fn alloc_empty_in(linked: &Arc<Linked>) -> Result<Self, HandleError> {
        let tj = serde_json::json!({
            "kind": "map",
            "key": K::baml_type(),
            "value": V::baml_type(),
        })
        .to_string();
        let handle = ObjectHandle::alloc_typed(linked, &tj, |w| {
            w.count(0);
        })?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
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

    #[allow(clippy::needless_pass_by_value)]
    pub fn contains_key(&self, key: impl SlotInput<K>) -> Result<bool, HandleError> {
        let api = self.inner.linked.api()?;
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_slot(w))?;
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

    #[allow(clippy::needless_pass_by_value)]
    pub fn set(&self, key: impl SlotInput<K>, value: impl SlotInput<V>) -> Result<(), HandleError> {
        let api = self.inner.linked.api()?;
        let mut kbuf = EncodeBuf::new();
        let ksent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_slot(w))?;
        let mut vbuf = EncodeBuf::new();
        let vsent =
            match encode_for_handle_op(&mut vbuf, &self.inner.linked, |w| value.encode_slot(w)) {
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

impl<K, V: Decode> MapRef<K, V> {
    #[allow(clippy::needless_pass_by_value)]
    pub fn get(&self, key: impl SlotInput<K>) -> Result<Option<V>, Error> {
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_slot(w))?;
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
        let v = V::decode(&mut r)?;
        r.finish()?;
        Ok(Some(v))
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn delete(&self, key: impl SlotInput<K>) -> Result<Option<V>, Error> {
        let api = self.inner.linked.api()?;
        let _window = super::host::Window::open();
        let mut kbuf = EncodeBuf::new();
        let sent = encode_for_handle_op(&mut kbuf, &self.inner.linked, |w| key.encode_slot(w))?;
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
        let v = V::decode(&mut r)?;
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

impl<K: DecodeMapKey, V: Decode> MapRef<K, V> {
    pub fn entries(&self) -> Result<Vec<(K, V)>, Error> {
        let _window = super::host::Window::open();
        let bytes = self.inner.map_entries_bytes()?;
        let mut r = Reader::new(&bytes, &self.inner.linked);
        let count = r.count()?;
        let mut out = Vec::with_capacity(r.capacity(count));
        for _ in 0..count {
            let k = K::decode_map_key(&mut r)?;
            let v = V::decode(&mut r)?;
            out.push((k, v));
        }
        r.finish()?;
        Ok(out)
    }
}

impl<K: BamlType, V: BamlType> BamlType for MapRef<K, V> {
    fn baml_type() -> serde_json::Value {
        serde_json::json!({
            "kind": "map",
            "key": K::baml_type(),
            "value": V::baml_type(),
        })
    }
}
impl<K, V> Encode for MapRef<K, V> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<K, V> Decode for MapRef<K, V> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::MAP)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}
impl<K, V> EncodeDynamic for MapRef<K, V> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<K: FromDynamic, V: FromDynamic> FromDynamic for MapRef<K, V> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        const RC_ERR_TYPE_MISMATCH: i32 = -5;
        let pos = r.position();
        if r.u8()? == tag::REF_HANDLE {
            let id_pos = r.position();
            let id = r.u64()?;
            let kind = r.u8()?;
            let _type_id = r.u32()?;
            if kind == handle_kind::MAP {
                let linked = r.linked_arc();
                if let Ok(api) = linked.api() {
                    // Probe map value type via sentinel key (only when absent; immediately deleted).
                    let probe_key: &[u8] = &[
                        tag::STRING,
                        18,
                        0,
                        0,
                        0,
                        b'_',
                        b'_',
                        b'b',
                        b'a',
                        b'm',
                        b'l',
                        b'_',
                        b'p',
                        b'r',
                        b'o',
                        b'b',
                        b'e',
                        b'_',
                        b'k',
                        b'e',
                        b'y',
                        b'_',
                        b'_',
                    ];
                    let mut present = 0u8;
                    let has_rc = unsafe {
                        (api.map_has)(id, probe_key.as_ptr(), probe_key.len(), &raw mut present)
                    };
                    let mut type_ok = true;
                    if has_rc == OK && present == 0 {
                        let null_slot = [tag::NULL];
                        let nrc = unsafe {
                            (api.map_set)(
                                id,
                                probe_key.as_ptr(),
                                probe_key.len(),
                                null_slot.as_ptr(),
                                null_slot.len(),
                            )
                        };
                        if nrc == OK {
                            let mut deleted = 0u8;
                            let mut buf = [0u8; 64];
                            let mut out_len = 0usize;
                            let mut take_id = 0u64;
                            unsafe {
                                (api.map_delete)(
                                    id,
                                    probe_key.as_ptr(),
                                    probe_key.len(),
                                    &raw mut deleted,
                                    buf.as_mut_ptr(),
                                    buf.len(),
                                    &raw mut out_len,
                                    &raw mut take_id,
                                );
                            }
                            if !V::ACCEPTS_NULL {
                                type_ok = false;
                            }
                        } else if nrc == RC_ERR_TYPE_MISMATCH && V::ACCEPTS_NULL {
                            type_ok = false;
                        }
                        if type_ok && let Some(probe) = V::probe_slot() {
                            let prc = unsafe {
                                (api.map_set)(
                                    id,
                                    probe_key.as_ptr(),
                                    probe_key.len(),
                                    probe.as_ptr(),
                                    probe.len(),
                                )
                            };
                            if prc == OK {
                                let mut deleted = 0u8;
                                let mut buf = [0u8; 64];
                                let mut out_len = 0usize;
                                let mut take_id = 0u64;
                                unsafe {
                                    (api.map_delete)(
                                        id,
                                        probe_key.as_ptr(),
                                        probe_key.len(),
                                        &raw mut deleted,
                                        buf.as_mut_ptr(),
                                        buf.len(),
                                        &raw mut out_len,
                                        &raw mut take_id,
                                    );
                                }
                            } else if prc == RC_ERR_TYPE_MISMATCH {
                                type_ok = false;
                            }
                        }
                    }
                    if type_ok
                        && let Ok(bytes) =
                            run_staged_op(&linked, id, |out, cap, out_len, take_id| unsafe {
                                (api.map_entries)(id, out, cap, out_len, take_id)
                            })
                    {
                        let mut er = Reader::new(&bytes, &linked);
                        let mut all_ok = false;
                        if let Ok(count) = er.u32() {
                            all_ok = true;
                            for _ in 0..count {
                                match K::from_dynamic(&mut er) {
                                    Ok(Some(_)) => {}
                                    Ok(None) => {
                                        all_ok = false;
                                        break;
                                    }
                                    Err(e) => {
                                        unsafe {
                                            (api.release)(id);
                                        }
                                        return Err(e);
                                    }
                                }
                                match V::from_dynamic(&mut er) {
                                    Ok(Some(_)) => {}
                                    Ok(None) => {
                                        all_ok = false;
                                        break;
                                    }
                                    Err(e) => {
                                        unsafe {
                                            (api.release)(id);
                                        }
                                        return Err(e);
                                    }
                                }
                            }
                            if all_ok && er.finish().is_err() {
                                all_ok = false;
                            }
                        }
                        if all_ok {
                            let handle = r.adopt_handle(id_pos, id)?;
                            return Ok(Some(Self {
                                inner: ObjectHandle::from_parts(handle, linked),
                                _marker: PhantomData,
                            }));
                        }
                    }
                }
            }
        }
        r.seek(pos);
        Ok(None)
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

    fn get_at<E: Decode>(&self, index: usize) -> Result<E, Error> {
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
        let v = E::decode(&mut r)?;
        r.finish()?;
        Ok(v)
    }
}

impl<T> Encode for TupleRef<T> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T> Decode for TupleRef<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::TUPLE)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
    }
}
impl<T> EncodeDynamic for TupleRef<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
macro_rules! impl_tuple_ref_access {
    ($n:expr; $($t:ident $it:ident $idx:tt $getter:ident),+) => {
        impl<$($t: Decode),+> TupleRef<($($t,)+)> {
            $(
                pub fn $getter(&self) -> Result<$t, Error> {
                    self.get_at::<$t>($idx)
                }
            )+
        }

        impl<$($t: FromDynamic),+> FromDynamic for TupleRef<($($t,)+)> {
            fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
                let pos = r.position();
                if r.u8()? == tag::REF_HANDLE {
                    let id_pos = r.position();
                    let id = r.u64()?;
                    let kind = r.u8()?;
                    let _type_id = r.u32()?;
                    if kind == handle_kind::TUPLE {
                        let linked = r.linked_arc();
                        if let Ok(api) = linked.api() {
                            let mut len = 0u64;
                            let rc = unsafe { (api.tuple_len)(id, &raw mut len) };
                            if rc == OK && len == $n {
                                let mut all_ok = true;
                                $(
                                    if all_ok {
                                        match run_staged_op(&linked, id, |out, cap, out_len, take_id| unsafe {
                                            (api.tuple_get)(id, $idx, out, cap, out_len, take_id)
                                        }) {
                                            Ok(bytes) => {
                                                match slot_matches_dynamic::<$t>(&linked, &bytes) {
                                                    Ok(true) => {}
                                                    Ok(false) => {
                                                        all_ok = false;
                                                    }
                                                    Err(e) => {
                                                        unsafe {
                                                            (api.release)(id);
                                                        }
                                                        return Err(e);
                                                    }
                                                }
                                            }
                                            Err(_) => {
                                                all_ok = false;
                                            }
                                        }
                                    }
                                )+
                                if all_ok {
                                    let handle = r.adopt_handle(id_pos, id)?;
                                    return Ok(Some(Self {
                                        inner: ObjectHandle::from_parts(handle, linked),
                                        _marker: PhantomData,
                                    }));
                                }
                            }
                        }
                    }
                }
                r.seek(pos);
                Ok(None)
            }
        }

        impl<$($t: BamlType),+> TupleRef<($($t,)+)> {
            #[doc(hidden)]
            pub fn alloc_in<$($it: SlotInput<$t>),+>(
                linked: &Arc<Linked>,
                values: ($($it,)+),
            ) -> Result<Self, HandleError> {
                let tj = serde_json::json!({
                    "kind": "tuple",
                    "items": [$($t::baml_type()),+]
                })
                .to_string();
                let handle = ObjectHandle::alloc_typed(linked, &tj, |w| {
                    w.count($n);
                    $(values.$idx.encode_slot(w);)+
                })?;
                Ok(Self {
                    inner: handle,
                    _marker: PhantomData,
                })
            }
        }
    };
}

impl_tuple_ref_access!(1; T0 I0 0 get_0);
impl_tuple_ref_access!(2; T0 I0 0 get_0, T1 I1 1 get_1);
impl_tuple_ref_access!(3; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2);
impl_tuple_ref_access!(4; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3);
impl_tuple_ref_access!(5; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4);
impl_tuple_ref_access!(6; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5);
impl_tuple_ref_access!(7; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6);
impl_tuple_ref_access!(8; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7);
impl_tuple_ref_access!(9; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8);
impl_tuple_ref_access!(10; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9);
impl_tuple_ref_access!(11; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10);
impl_tuple_ref_access!(12; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11);
impl_tuple_ref_access!(13; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12);
impl_tuple_ref_access!(14; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13);
impl_tuple_ref_access!(15; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14);
impl_tuple_ref_access!(16; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15);
impl_tuple_ref_access!(17; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16);
impl_tuple_ref_access!(18; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17);
impl_tuple_ref_access!(19; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18);
impl_tuple_ref_access!(20; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19);
impl_tuple_ref_access!(21; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20);
impl_tuple_ref_access!(22; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21);
impl_tuple_ref_access!(23; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22);
impl_tuple_ref_access!(24; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23);
impl_tuple_ref_access!(25; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24);
impl_tuple_ref_access!(26; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24, T25 I25 25 get_25);
impl_tuple_ref_access!(27; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24, T25 I25 25 get_25, T26 I26 26 get_26);
impl_tuple_ref_access!(28; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24, T25 I25 25 get_25, T26 I26 26 get_26, T27 I27 27 get_27);
impl_tuple_ref_access!(29; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24, T25 I25 25 get_25, T26 I26 26 get_26, T27 I27 27 get_27, T28 I28 28 get_28);
impl_tuple_ref_access!(30; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24, T25 I25 25 get_25, T26 I26 26 get_26, T27 I27 27 get_27, T28 I28 28 get_28, T29 I29 29 get_29);
impl_tuple_ref_access!(31; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24, T25 I25 25 get_25, T26 I26 26 get_26, T27 I27 27 get_27, T28 I28 28 get_28, T29 I29 29 get_29, T30 I30 30 get_30);
impl_tuple_ref_access!(32; T0 I0 0 get_0, T1 I1 1 get_1, T2 I2 2 get_2, T3 I3 3 get_3, T4 I4 4 get_4, T5 I5 5 get_5, T6 I6 6 get_6, T7 I7 7 get_7, T8 I8 8 get_8, T9 I9 9 get_9, T10 I10 10 get_10, T11 I11 11 get_11, T12 I12 12 get_12, T13 I13 13 get_13, T14 I14 14 get_14, T15 I15 15 get_15, T16 I16 16 get_16, T17 I17 17 get_17, T18 I18 18 get_18, T19 I19 19 get_19, T20 I20 20 get_20, T21 I21 21 get_21, T22 I22 22 get_22, T23 I23 23 get_23, T24 I24 24 get_24, T25 I25 25 get_25, T26 I26 26 get_26, T27 I27 27 get_27, T28 I28 28 get_28, T29 I29 29 get_29, T30 I30 30 get_30, T31 I31 31 get_31);

macro_rules! impl_tuple_ref_baml_type {
    (@step [$($acc:ident),*]) => {};
    (@step [$($acc:ident),*] $head:ident $(, $rest:ident)*) => {
        impl<$($acc: BamlType,)* $head: BamlType> BamlType for TupleRef<($($acc,)* $head,)> {
            fn baml_type() -> serde_json::Value {
                serde_json::json!({ "kind": "tuple", "items": [$($acc::baml_type(),)* $head::baml_type()] })
            }
        }
        impl_tuple_ref_baml_type!(@step [$($acc,)* $head] $($rest),*);
    };
    ($($t:ident),+ $(,)?) => {
        impl_tuple_ref_baml_type!(@step [] $($t),+);
    };
}

impl_tuple_ref_baml_type!(
    T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20,
    T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31,
);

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
    T: Decode + Send + 'static,
    E: FromDynamic + Send + 'static,
{
    pub fn await_with_timeout(self, timeout_ms: u64) -> FutureAwait<T, E> {
        let linked = Arc::clone(&self.inner.linked);
        let handle = self.inner.handle;
        FutureAwait {
            fut: Box::pin(async move {
                super::library::await_future_ref(
                    linked,
                    handle,
                    timeout_ms,
                    T::decode,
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
    T: Decode + Send + 'static,
    E: FromDynamic + Send + 'static,
{
    type Output = Result<T, Error<E>>;
    type IntoFuture = FutureAwait<T, E>;
    fn into_future(self) -> Self::IntoFuture {
        self.await_with_timeout(0)
    }
}

impl<T: BamlType, E: BamlType> BamlType for FutureRef<T, E> {
    fn baml_type() -> serde_json::Value {
        serde_json::json!({
            "kind": "future",
            "of": T::baml_type(),
            "throws": E::baml_type(),
        })
    }
}
impl<T, E> Encode for FutureRef<T, E> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_handle(self.inner.handle());
    }
}
impl<T, E> Decode for FutureRef<T, E> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::FUTURE)?;
        Ok(Self {
            inner: handle,
            _marker: PhantomData,
        })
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

impl<Args, Ret, Throws> Encode for BamlFunction<Args, Ret, Throws> {
    fn encode(&self, w: &mut Writer<'_>) {
        BamlFunction::encode(self, w);
    }
}
impl<Args, Ret, Throws> Decode for BamlFunction<Args, Ret, Throws> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (handle, _) = read_ref_handle_dynamic(r, handle_kind::FUNCTION)?;
        Ok(Self::from_library_parts(
            handle.into_handle(),
            r.linked_arc(),
        ))
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws>
where
    Args: super::FunctionArgs,
    Ret: Decode,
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
            Ret::decode,
            Throws::from_dynamic,
        )
        .await
    }

    pub fn call_ref_sync(&self, args: Args) -> Result<Ret, Error<Throws>> {
        self.call_ref_sync_with_options(args, CallOptions::default())
    }

    #[allow(clippy::needless_pass_by_value)]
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
            Ret::decode,
            Throws::from_dynamic,
        )
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws> {
    pub(crate) fn library_target_ref(&self) -> Result<(&Handle, &Arc<Linked>), Error<Throws>> {
        self.library_target_parts()
    }
}
