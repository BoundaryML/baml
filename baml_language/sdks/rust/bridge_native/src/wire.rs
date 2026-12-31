//! The byte writer and reader generated code encodes and decodes with.
//!
//! The format is the library's (`bex2_boundary/README.md`): little-endian
//! fixed-size integers, `u32` lengths, values laid out by their static type.
//! The writer never fails mid-value: a problem (a class the library does not
//! list, a length over `u32::MAX`) is kept as the first error and reported
//! once encoding ends, so generated encoders stay straight-line code.

use std::sync::Arc;

use num_bigint::{BigInt, Sign};

use super::{
    error::{DecodeError, EncodeError},
    function::Handle,
    host::Sent,
    library::Linked,
};

/// Flat Format v7 wire slot tags (strictly non-recursive).
pub mod tag {
    pub const NULL: u8 = 0;
    pub const BOOL: u8 = 1;
    pub const INT: u8 = 2;
    pub const FLOAT: u8 = 3;
    pub const STRING: u8 = 4;
    pub const BYTES: u8 = 5;
    pub const BIGINT: u8 = 6;
    pub const ENUM: u8 = 7;
    pub const UNLISTED_ENUM: u8 = 8;
    pub const HANDLE: u8 = 9;
    pub const REF_HANDLE: u8 = 10;
    pub const HOST_FN: u8 = 11;
    pub const HOST_VALUE: u8 = 12;
    pub const TYPE: u8 = 13;
    pub const OMITTED: u8 = 14;
    pub const PANIC_RECORD: u8 = 15;
}

/// Inline capacity of [`EncodeBuf`] before spilling to a heap `Vec<u8>`.
pub(crate) const INLINE_CAP: usize = 256;

/// Stack-first byte buffer for wire encoding.
///
/// Payloads up to [`INLINE_CAP`] bytes stay inline on the stack with zero heap
/// allocation; larger payloads promote once to a heap `Vec<u8>`.
#[allow(clippy::large_enum_variant)]
pub(crate) enum EncodeBuf {
    Inline { buf: [u8; INLINE_CAP], len: usize },
    Heap(Vec<u8>),
}

impl Default for EncodeBuf {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl std::ops::Deref for EncodeBuf {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl EncodeBuf {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self::Inline {
            buf: [0u8; INLINE_CAP],
            len: 0,
        }
    }

    #[inline]
    pub(crate) fn from_slice(bytes: &[u8]) -> Self {
        if bytes.len() <= INLINE_CAP {
            let mut buf = [0u8; INLINE_CAP];
            buf[..bytes.len()].copy_from_slice(bytes);
            Self::Inline {
                buf,
                len: bytes.len(),
            }
        } else {
            Self::Heap(bytes.to_vec())
        }
    }

    #[inline]
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Inline { buf, len } => &buf[..*len],
            Self::Heap(vec) => vec.as_slice(),
        }
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Inline { len, .. } => *len,
            Self::Heap(vec) => vec.len(),
        }
    }

    #[inline]
    pub(crate) fn clear(&mut self) {
        match self {
            Self::Inline { len, .. } => *len = 0,
            Self::Heap(vec) => vec.clear(),
        }
    }

    #[inline]
    pub(crate) fn reserve(&mut self, additional: usize) {
        match self {
            Self::Inline { buf, len } => {
                if additional > INLINE_CAP - *len {
                    let cap = len.saturating_add(additional).max(INLINE_CAP * 2);
                    let mut vec = Vec::with_capacity(cap);
                    vec.extend_from_slice(&buf[..*len]);
                    *self = Self::Heap(vec);
                }
            }
            Self::Heap(vec) => vec.reserve(additional),
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, byte: u8) {
        match self {
            Self::Inline { buf, len } if *len < INLINE_CAP => {
                buf[*len] = byte;
                *len += 1;
            }
            _ => {
                self.reserve(1);
                if let Self::Heap(vec) = self {
                    vec.push(byte);
                }
            }
        }
    }

    #[inline]
    pub(crate) fn extend_from_slice(&mut self, bytes: &[u8]) {
        match self {
            Self::Inline { buf, len } if bytes.len() <= INLINE_CAP - *len => {
                let end = *len + bytes.len();
                buf[*len..end].copy_from_slice(bytes);
                *len = end;
            }
            _ => {
                self.reserve(bytes.len());
                if let Self::Heap(vec) = self {
                    vec.extend_from_slice(bytes);
                }
            }
        }
    }

    #[inline]
    pub(crate) fn extend_chunks<const K: usize, T>(
        &mut self,
        items: &[T],
        mut encode: impl FnMut(&T) -> [u8; K],
    ) {
        let Some(total) = items.len().checked_mul(K) else {
            return;
        };
        if total == 0 {
            return;
        }
        self.reserve(total);
        match self {
            Self::Inline { buf, len } => {
                let start = *len;
                let end = start + total;
                for (chunk, item) in buf[start..end].as_chunks_mut::<K>().0.iter_mut().zip(items) {
                    *chunk = encode(item);
                }
                *len = end;
            }
            Self::Heap(vec) => {
                let start = vec.len();
                vec.resize(start + total, 0);
                for (chunk, item) in vec[start..].as_chunks_mut::<K>().0.iter_mut().zip(items) {
                    *chunk = encode(item);
                }
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn splice(&mut self, at: usize, remove: usize, bytes: &[u8]) {
        match self {
            Self::Inline { buf, len } => {
                let at = at.min(*len);
                let end = at.saturating_add(remove).min(*len);
                let removed = end - at;
                let new_len = (*len - removed).saturating_add(bytes.len());
                if new_len <= INLINE_CAP {
                    let tail_dest = at + bytes.len();
                    buf.copy_within(end..*len, tail_dest);
                    buf[at..tail_dest].copy_from_slice(bytes);
                    *len = new_len;
                } else {
                    let mut vec = Vec::with_capacity(new_len.max(INLINE_CAP * 2));
                    vec.extend_from_slice(&buf[..at]);
                    vec.extend_from_slice(bytes);
                    vec.extend_from_slice(&buf[end..*len]);
                    *self = Self::Heap(vec);
                }
            }
            Self::Heap(vec) => {
                let at = at.min(vec.len());
                let end = at.saturating_add(remove).min(vec.len());
                vec.splice(at..end, bytes.iter().copied());
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn is_inline(&self) -> bool {
        matches!(self, Self::Inline { .. })
    }

    #[cfg(test)]
    pub(crate) fn into_vec(self) -> Vec<u8> {
        match self {
            Self::Inline { buf, len } => buf[..len].to_vec(),
            Self::Heap(vec) => vec,
        }
    }
}

/// Writes argument bytes (host → library).
pub struct Writer<'a> {
    buf: &'a mut EncodeBuf,
    linked: &'a Arc<Linked>,
    error: Option<EncodeError>,
    /// What the bytes hand over to the library (host values, host
    /// functions, pinned handles).
    pub(crate) sent: Sent,
    /// Nesting depth of the value being written (classes and dynamic
    /// values count; see [`Writer::enter`]).
    depth: usize,
    /// Library image and generation cached for any host values or callbacks
    /// registered while writing these bytes.
    generation: Option<super::host::Generation>,
}

/// Rolls back any host value tokens, host functions, or pins registered in this
/// writer if encoding unwinds before `Writer::finish_sent` transfers ownership.
impl Drop for Writer<'_> {
    fn drop(&mut self) {
        if !self.sent.tokens.is_empty()
            || !self.sent.host_fns.is_empty()
            || !self.sent.pins.is_empty()
        {
            std::mem::take(&mut self.sent).undo();
        }
    }
}

/// The deepest value the library reads (`bex2_boundary/README.md`).
pub(crate) const MAX_DEPTH: usize = 256;

impl<'a> Writer<'a> {
    pub(crate) fn new(buf: &'a mut EncodeBuf, linked: &'a Arc<Linked>) -> Self {
        buf.clear();
        Self {
            buf,
            linked,
            error: None,
            sent: Sent::default(),
            depth: 0,
            generation: None,
        }
    }

    /// Which library image and generation these bytes are being written for.
    pub(crate) fn generation(&mut self) -> super::host::Generation {
        *self
            .generation
            .get_or_insert_with(|| self.linked.generation())
    }

    /// Enters one nesting level. Past `MAX_DEPTH` it records
    /// `EncodeError::TooDeep` and returns `false`: the caller writes nothing
    /// more below (the call is refused before it is sent, as today's back
    /// end refuses a value deeper than its wire allows).
    #[inline]
    pub fn enter(&mut self) -> bool {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            self.fail(EncodeError::TooDeep { limit: MAX_DEPTH });
            false
        } else {
            true
        }
    }

    /// Leaves the level [`enter`](Self::enter) entered.
    #[inline]
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Current nesting depth entered on this writer.
    #[inline]
    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    /// Records that a value is not the one its type allows (a literal field
    /// holding another value, an enum value of another variant).
    pub fn invalid(&mut self, expected: &str) {
        self.fail(EncodeError::WrongValue {
            expected: expected.to_string(),
        });
    }

    /// Records that the value cannot be sent, with the reason.
    pub fn refuse(&mut self, reason: String) {
        self.fail(EncodeError::TypeMismatch { reason });
    }

    /// The first error, and what the bytes sent: on an error the caller
    /// gives that back (`Sent::undo`), since the bytes never reach the
    /// library.
    pub(crate) fn finish_sent(mut self) -> Result<Sent, (EncodeError, Sent)> {
        let sent = std::mem::take(&mut self.sent);
        match self.error.take() {
            None => Ok(sent),
            Some(e) => Err((e, sent)),
        }
    }

    /// The first error seen so far, taken (used to name the argument).
    #[doc(hidden)]
    pub fn take_error(&mut self) -> Option<EncodeError> {
        self.error.take()
    }

    pub(crate) fn fail(&mut self, error: EncodeError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
    }

    #[inline]
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    /// Where the next byte goes (a generic union's optional arm marks where
    /// its own presence byte starts).
    #[doc(hidden)]
    pub fn position(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    #[inline]
    pub fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// A handle the library issued, pinned until the call ends.
    pub fn handle(&mut self, handle: &Handle) {
        self.u64(handle.id());
        self.sent.pins.push(handle.clone());
    }

    /// A host function: kind 1 and the id of the closure, registered for
    /// these bytes.
    pub fn host_fn<Args, Ret, Marker, C: super::host::HostCallback<Args, Ret, Marker>>(
        &mut self,
        callback: C,
    ) {
        callback.send(self);
    }

    /// A function value sent back (kind 0 and its handle).
    pub fn function<A, R, E>(&mut self, function: &super::BamlFunction<A, R, E>) {
        function.encode(self);
    }

    /// A `baml.host.Value` (tag 17 and its token).
    pub fn host_value(&mut self, value: &super::HostValue) {
        value.send(self);
    }

    #[inline]
    pub fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }

    /// A length or element count.
    #[inline]
    pub fn count(&mut self, n: usize) {
        match u32::try_from(n) {
            Ok(n) => self.u32(n),
            Err(_) => {
                self.fail(EncodeError::TooLong);
                self.u32(0);
            }
        }
    }

    #[inline]
    pub fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    #[inline]
    pub fn bytes(&mut self, b: &[u8]) {
        self.count(b.len());
        self.buf.extend_from_slice(b);
    }

    /// Writes a length-prefixed slice of `i64` values with a single upfront
    /// capacity reservation.
    #[inline]
    pub fn i64_slice(&mut self, values: &[i64]) {
        if values.len().checked_mul(8).is_none() {
            self.fail(EncodeError::TooLong);
            self.u32(0);
            return;
        }
        self.count(values.len());
        self.buf.extend_chunks(values, |&v| v.to_le_bytes());
    }

    /// Writes a length-prefixed slice of `f64` values with a single upfront
    /// capacity reservation.
    #[inline]
    pub fn f64_slice(&mut self, values: &[f64]) {
        if values.len().checked_mul(8).is_none() {
            self.fail(EncodeError::TooLong);
            self.u32(0);
            return;
        }
        self.count(values.len());
        self.buf
            .extend_chunks(values, |&v| v.to_bits().to_le_bytes());
    }

    /// Writes a length-prefixed slice of `bool` values with a single upfront
    /// capacity reservation.
    #[inline]
    pub fn bool_slice(&mut self, values: &[bool]) {
        self.count(values.len());
        self.buf.extend_chunks(values, |&v| [u8::from(v)]);
    }

    pub fn bigint(&mut self, v: &BigInt) {
        let (sign, magnitude) = v.to_bytes_le();
        self.bool(sign == Sign::Minus);
        if sign == Sign::NoSign {
            self.count(0);
        } else {
            self.bytes(&magnitude);
        }
    }

    /// Writes a flat `NULL` slot.
    #[inline]
    pub fn slot_null(&mut self) {
        self.buf.push(tag::NULL);
    }

    /// Writes a flat `OMITTED` slot (default parameter in export calls).
    #[inline]
    pub fn slot_omitted(&mut self) {
        self.buf.push(tag::OMITTED);
    }

    /// Writes a flat `BOOL` slot.
    #[inline]
    pub fn slot_bool(&mut self, v: bool) {
        self.buf.push(tag::BOOL);
        self.bool(v);
    }

    /// Writes a flat `INT` slot.
    #[inline]
    pub fn slot_int(&mut self, v: i64) {
        self.buf.push(tag::INT);
        self.i64(v);
    }

    /// Writes a flat `FLOAT` slot.
    #[inline]
    pub fn slot_float(&mut self, v: f64) {
        self.buf.push(tag::FLOAT);
        self.f64(v);
    }

    /// Writes a flat `STRING` leaf slot.
    #[inline]
    pub fn slot_string(&mut self, s: &str) {
        self.buf.push(tag::STRING);
        self.str(s);
    }

    /// Writes a flat `BYTES` leaf slot.
    #[inline]
    pub fn slot_bytes(&mut self, b: &[u8]) {
        self.buf.push(tag::BYTES);
        self.bytes(b);
    }

    /// Writes a flat `BIGINT` leaf slot.
    #[inline]
    pub fn slot_bigint(&mut self, v: &BigInt) {
        self.buf.push(tag::BIGINT);
        self.bigint(v);
    }

    /// Writes a flat `ENUM` slot.
    #[inline]
    pub fn slot_enum(&mut self, type_id: u32, variant: u32) {
        self.buf.push(tag::ENUM);
        self.u32(type_id);
        self.u32(variant);
    }

    /// Writes a flat `HANDLE` slot, pinning `handle` until the call completes.
    #[inline]
    pub fn slot_handle(&mut self, handle: &Handle) {
        self.buf.push(tag::HANDLE);
        self.handle(handle);
    }

    /// Writes an omitted argument slot (`slot_tag::OMITTED`).
    #[inline]
    pub fn absent(&mut self) {
        self.buf.push(tag::OMITTED);
    }

    /// The library's id of the SDK's type number `index`, for a tag 10 or 11
    /// value. A type the library does not list records an error.
    #[inline]
    pub fn type_id(&mut self, index: usize) -> u32 {
        if let Some(reason) = self.linked.type_error(index) {
            let reason = reason.to_string();
            self.fail(EncodeError::TypeMismatch { reason });
            return 0;
        }
        match self.linked.type_id(index) {
            Some(id) => id,
            None => {
                self.fail(EncodeError::UnknownType {
                    name: self.linked.type_name(index),
                });
                0
            }
        }
    }

    #[doc(hidden)]
    pub fn linked(&self) -> &'a Linked {
        self.linked
    }

    pub(crate) fn linked_arc(&self) -> &'a Arc<Linked> {
        self.linked
    }
}

/// Reads result bytes (library → host).
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    linked: &'a Arc<Linked>,
    /// Handles already read from these bytes by another reader (a thrown
    /// value is read twice): one owner per encoded handle occurrence
    /// (keyed by wire byte offset and handle id), shared between passes.
    handles: Option<&'a std::cell::RefCell<std::collections::HashMap<(usize, u64), Handle>>>,
    /// Optional per-occurrence adoption tracker used by batch decoders
    /// (`ListRef::slice`, `MapRef::keys`, `MapRef::entries`, JSON list/map)
    /// to release any unadopted handle wire counts if decoding stops early.
    adopted_offsets: Option<&'a std::cell::RefCell<std::collections::HashSet<(usize, u64)>>>,
    /// Offset of the handle adopted by this reader when `handles` is `None`
    /// (zero-allocation tracking for single-slot cleanup on decode failure).
    adopted_pos: std::cell::Cell<Option<usize>>,
}

impl<'a> Reader<'a> {
    #[doc(hidden)]
    pub fn new(buf: &'a [u8], linked: &'a Arc<Linked>) -> Self {
        Self {
            buf,
            pos: 0,
            linked,
            handles: None,
            adopted_offsets: None,
            adopted_pos: std::cell::Cell::new(None),
        }
    }

    /// Shares the handles read with every reader given the same table.
    pub(crate) fn with_handles(
        mut self,
        handles: &'a std::cell::RefCell<std::collections::HashMap<(usize, u64), Handle>>,
    ) -> Self {
        self.handles = Some(handles);
        self
    }

    /// Records every `(byte_offset, handle_id)` adopted through this reader.
    pub(crate) fn with_adopted_tracker(
        mut self,
        adopted_offsets: &'a std::cell::RefCell<std::collections::HashSet<(usize, u64)>>,
    ) -> Self {
        self.adopted_offsets = Some(adopted_offsets);
        self
    }

    /// Fails when bytes are left over.
    pub fn finish(&self) -> Result<(), DecodeError> {
        let left = self.buf.len() - self.pos;
        if left == 0 {
            Ok(())
        } else {
            Err(DecodeError::TrailingBytes { count: left })
        }
    }

    #[inline]
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    #[inline]
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::Truncated)?;
        let slice = self.buf.get(self.pos..end).ok_or(DecodeError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    #[inline]
    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let slice = self.take(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(slice);
        Ok(out)
    }

    #[inline]
    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        let b = *self.buf.get(self.pos).ok_or(DecodeError::Truncated)?;
        self.pos += 1;
        Ok(b)
    }

    #[inline]
    pub fn bool(&mut self) -> Result<bool, DecodeError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            byte => Err(DecodeError::InvalidBool { byte }),
        }
    }

    #[inline]
    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    #[inline]
    pub fn i64(&mut self) -> Result<i64, DecodeError> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    #[inline]
    pub fn f64(&mut self) -> Result<f64, DecodeError> {
        Ok(f64::from_bits(u64::from_le_bytes(self.array()?)))
    }

    #[inline]
    pub fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    /// A handle the library issued (released when the last owner drops it).
    pub fn handle(&mut self) -> Result<Handle, DecodeError> {
        let pos = self.pos;
        let id = self.u64()?;
        self.adopt_handle(pos, id)
    }

    /// Adopts an already-read handle ID at byte offset `pos`.
    ///
    /// Trial decoders read the raw `u64` id, kind, and type_id first and only
    /// call `adopt_handle` after all checks pass, so a failed trial never
    /// creates and drops an owning [`Handle`] (which would call `baml_lib_release`).
    #[doc(hidden)]
    pub fn adopt_handle(&self, pos: usize, id: u64) -> Result<Handle, DecodeError> {
        if id == 0 {
            return Err(DecodeError::WrongType {
                expected: "a handle",
                got: "0",
            });
        }
        let release = self.linked.release_fn();
        let load = self.linked.load_id();
        if let Some(tracker) = self.adopted_offsets {
            tracker.borrow_mut().insert((pos, id));
        }
        Ok(match self.handles {
            Some(handles) => handles
                .borrow_mut()
                .entry((pos, id))
                .or_insert_with(|| Handle::new(id, load, release))
                .clone(),
            None => {
                self.adopted_pos.set(Some(pos));
                Handle::new(id, load, release)
            }
        })
    }

    /// Resolves the canonical [`RealizedTy`](super::RealizedTy) for a `REF_HANDLE`
    /// slot `(hid, rtid)` using `Linked`'s O(1) cache (falling back to
    /// `baml_lib_realized_type` / `baml_lib_handle_type`).
    #[doc(hidden)]
    pub fn resolve_handle_ty(
        &self,
        hid: u64,
        rtid: u32,
    ) -> Result<Arc<super::realized_ty::RealizedTy>, DecodeError> {
        self.linked.resolve_realized_type(hid, rtid)
    }

    /// Releases an unadopted single-slot `REF_HANDLE` in `self.buf` when
    /// top-level decoding fails before adoption (Invariant T4 leak safety).
    #[allow(unsafe_code)]
    pub(crate) fn release_unadopted_ref_handle(&self) {
        if self.buf.first() != Some(&tag::REF_HANDLE) || self.buf.len() < 9 {
            return;
        }
        let Ok(raw) = <[u8; 8]>::try_from(&self.buf[1..9]) else {
            return;
        };
        let hid = u64::from_le_bytes(raw);
        if hid == 0 {
            return;
        }
        let already_adopted = match self.handles {
            Some(handles) => handles.borrow().contains_key(&(1, hid)),
            None => self.adopted_pos.get() == Some(1),
        };
        if !already_adopted && let Some(release) = self.linked.release_fn() {
            // SAFETY: releasing a raw handle ID that was never adopted into a `Handle`.
            unsafe {
                release(hid);
            }
        }
    }

    /// A `baml.host.Value` (tag 17 and its token).
    pub fn host_value(&mut self) -> Result<super::HostValue, DecodeError> {
        <super::HostValue as super::codec::Decode>::decode(self)
    }

    /// The qualified name of the library's type `id`.
    pub fn type_name(&self, id: u32) -> Option<&'a str> {
        self.linked.described(id).map(|d| d.qualified.as_str())
    }

    /// An element count.
    #[inline]
    pub fn count(&mut self) -> Result<usize, DecodeError> {
        Ok(self.u32()? as usize)
    }

    /// Room to reserve for `n` elements: never more than the bytes left, so
    /// a bad count cannot make the host allocate without bound.
    #[inline]
    pub fn capacity(&self, n: usize) -> usize {
        n.min(self.remaining())
    }

    #[inline]
    pub fn byte_slice(&mut self) -> Result<&'a [u8], DecodeError> {
        let n = self.count()?;
        self.take(n)
    }

    #[inline]
    pub fn bytes(&mut self) -> Result<Vec<u8>, DecodeError> {
        Ok(self.byte_slice()?.to_vec())
    }

    /// Reads a length-prefixed list of `i64` values with a single upfront
    /// bounds check and contiguous little-endian conversion.
    #[inline]
    pub fn i64_vec(&mut self) -> Result<Vec<i64>, DecodeError> {
        let n = self.count()?;
        let byte_len = n.checked_mul(8).ok_or(DecodeError::Truncated)?;
        let bytes = self.take(byte_len)?;
        Ok(bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&chunk| i64::from_le_bytes(chunk))
            .collect())
    }

    /// Reads a length-prefixed list of `f64` values with a single upfront
    /// bounds check and contiguous little-endian conversion.
    #[inline]
    pub fn f64_vec(&mut self) -> Result<Vec<f64>, DecodeError> {
        let n = self.count()?;
        let byte_len = n.checked_mul(8).ok_or(DecodeError::Truncated)?;
        let bytes = self.take(byte_len)?;
        Ok(bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&chunk| f64::from_bits(u64::from_le_bytes(chunk)))
            .collect())
    }

    /// Reads a length-prefixed list of `bool` values with a single upfront
    /// bounds check and bulk byte validation before allocating.
    #[inline]
    pub fn bool_vec(&mut self) -> Result<Vec<bool>, DecodeError> {
        let n = self.count()?;
        let bytes = self.take(n)?;
        if let Some(&byte) = bytes.iter().find(|&&b| b > 1) {
            return Err(DecodeError::InvalidBool { byte });
        }
        Ok(bytes.iter().map(|&b| b != 0).collect())
    }

    #[inline]
    pub fn str(&mut self) -> Result<&'a str, DecodeError> {
        let bytes = self.byte_slice()?;
        std::str::from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8)
    }

    #[inline]
    pub fn string(&mut self) -> Result<String, DecodeError> {
        self.str().map(str::to_owned)
    }

    pub fn bigint(&mut self) -> Result<BigInt, DecodeError> {
        let negative = self.bool()?;
        let magnitude = self.byte_slice()?;
        let sign = if negative { Sign::Minus } else { Sign::Plus };
        Ok(BigInt::from_bytes_le(sign, magnitude))
    }

    /// The SDK type number of a library type id, if the SDK knows the type.
    #[inline]
    pub fn sdk_type(&self, id: u32) -> Option<usize> {
        self.linked.sdk_type(id)
    }

    /// Whether the library type `id` is the SDK's type number `index`. An
    /// error when it is but the library's version of it differs from the
    /// SDK's, so a value of a changed type is never read as the SDK's.
    #[inline]
    pub fn is_type(&self, id: u32, index: usize) -> Result<bool, DecodeError> {
        self.linked.is_type(id, index)
    }

    #[doc(hidden)]
    pub fn linked(&self) -> &'a Linked {
        self.linked
    }

    #[doc(hidden)]
    pub fn linked_arc(&self) -> Arc<Linked> {
        Arc::clone(self.linked)
    }

    /// The position, to come back to (used to read a thrown value twice).
    #[inline]
    pub fn position(&self) -> usize {
        self.pos
    }

    #[inline]
    pub fn seek(&mut self, pos: usize) {
        self.pos = pos.min(self.buf.len());
    }
}

/// Scans a single flat Format v7 slot in `buf` starting at `*pos`, appending
/// every `(id_byte_offset, handle_id)` wire handle occurrence to `out`.
fn scan_slot_handles(
    buf: &[u8],
    pos: &mut usize,
    out: &mut Vec<(usize, u64)>,
    depth: usize,
) -> bool {
    if depth > 64 {
        return false;
    }
    let Some(&t) = buf.get(*pos) else {
        return false;
    };
    *pos += 1;
    let skip = |pos: &mut usize, n: usize| -> bool {
        let Some(end) = pos.checked_add(n) else {
            return false;
        };
        if end > buf.len() {
            return false;
        }
        *pos = end;
        true
    };
    let read_u32 = |pos: &mut usize| -> Option<u32> {
        let end = pos.checked_add(4)?;
        let bytes: [u8; 4] = buf.get(*pos..end)?.try_into().ok()?;
        *pos = end;
        Some(u32::from_le_bytes(bytes))
    };
    let read_u64 = |pos: &mut usize| -> Option<u64> {
        let end = pos.checked_add(8)?;
        let bytes: [u8; 8] = buf.get(*pos..end)?.try_into().ok()?;
        *pos = end;
        Some(u64::from_le_bytes(bytes))
    };
    let skip_bytes = |pos: &mut usize| -> bool {
        let Some(n) = read_u32(pos) else {
            return false;
        };
        skip(pos, n as usize)
    };
    match t {
        tag::NULL | tag::OMITTED => true,
        tag::BOOL => skip(pos, 1),
        tag::INT | tag::FLOAT | tag::HOST_FN | tag::HOST_VALUE => skip(pos, 8),
        tag::STRING | tag::BYTES | tag::TYPE => skip_bytes(pos),
        tag::BIGINT => skip(pos, 1) && skip_bytes(pos),
        tag::ENUM => skip(pos, 8),
        tag::UNLISTED_ENUM => skip_bytes(pos) && skip_bytes(pos),
        tag::HANDLE => {
            let id_pos = *pos;
            let Some(hid) = read_u64(pos) else {
                return false;
            };
            if hid != 0 {
                out.push((id_pos, hid));
            }
            true
        }
        tag::REF_HANDLE => {
            let id_pos = *pos;
            let Some(hid) = read_u64(pos) else {
                return false;
            };
            if !skip(pos, 5) {
                return false;
            }
            if hid != 0 {
                out.push((id_pos, hid));
            }
            true
        }
        tag::PANIC_RECORD => {
            if !skip_bytes(pos) {
                return false;
            }
            let Some(n) = read_u32(pos) else {
                return false;
            };
            for _ in 0..n {
                if !skip_bytes(pos) || !scan_slot_handles(buf, pos, out, depth + 1) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// Scans a count-prefixed batch (`u32 count`, then `count * slots_per_item`
/// flat slots) and returns every `(id_byte_offset, handle_id)` occurrence.
fn scan_batch_handles(buf: &[u8], slots_per_item: usize) -> Vec<(usize, u64)> {
    let mut out = Vec::new();
    let Some(header) = buf.get(0..4) else {
        return out;
    };
    let count = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let Some(total_slots) = count.checked_mul(slots_per_item) else {
        return out;
    };
    let mut pos = 4;
    for _ in 0..total_slots {
        if !scan_slot_handles(buf, &mut pos, &mut out, 0) {
            break;
        }
    }
    out
}

/// RAII cleanup guard that releases every wire handle occurrence in a
/// count-prefixed batch that was not adopted by `Reader::adopt_handle`.
struct BatchHandleGuard<'a> {
    linked: &'a Linked,
    wire_handles: Vec<(usize, u64)>,
    adopted: &'a std::cell::RefCell<std::collections::HashSet<(usize, u64)>>,
}

impl Drop for BatchHandleGuard<'_> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.wire_handles.is_empty() {
            return;
        }
        let Some(release) = self.linked.release_fn() else {
            return;
        };
        let adopted = self.adopted.borrow();
        for &(pos, hid) in &self.wire_handles {
            if !adopted.contains(&(pos, hid)) {
                // SAFETY: releasing a raw wire handle occurrence that was never
                // adopted into an owning `Handle`.
                unsafe {
                    release(hid);
                }
            }
        }
    }
}

/// Decodes a count-prefixed batch of flat slots (`ListRef::slice`,
/// `MapRef::keys`, `MapRef::entries`, JSON list/map readers), guaranteeing that
/// every unadopted wire handle occurrence is released if decoding stops early
/// or leaves handles unconsumed while preserving all already-adopted handles.
pub(crate) fn decode_batch<T, E>(
    buf: &[u8],
    linked: &Arc<Linked>,
    slots_per_item: usize,
    decode: impl FnOnce(&mut Reader<'_>, usize) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<DecodeError>,
{
    let adopted = std::cell::RefCell::new(std::collections::HashSet::new());
    let _guard = BatchHandleGuard {
        linked,
        wire_handles: scan_batch_handles(buf, slots_per_item),
        adopted: &adopted,
    };
    let mut r = Reader::new(buf, linked).with_adopted_tracker(&adopted);
    let count = r.count()?;
    let val = decode(&mut r, count)?;
    r.finish()?;
    Ok(val)
}
