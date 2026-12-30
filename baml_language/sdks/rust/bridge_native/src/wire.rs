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

/// Tags of the self-describing form.
pub mod tag {
    pub const NULL: u8 = 0;
    pub const BOOL: u8 = 1;
    pub const INT: u8 = 2;
    pub const FLOAT: u8 = 3;
    pub const STRING: u8 = 4;
    pub const BYTES: u8 = 5;
    pub const BIGINT: u8 = 6;
    pub const LIST: u8 = 7;
    pub const MAP: u8 = 8;
    pub const TUPLE: u8 = 9;
    pub const INSTANCE: u8 = 10;
    pub const ENUM: u8 = 11;
    pub const HANDLE: u8 = 12;
    pub const UNLISTED_INSTANCE: u8 = 13;
    pub const UNLISTED_ENUM: u8 = 14;
    pub const HOST_FN: u8 = 15;
    pub const MEMBER: u8 = 16;
    pub const HOST_VALUE: u8 = 17;
    pub const TYPE: u8 = 18;
    pub const REF_HANDLE: u8 = 19;
}

/// Top-level argument presence/mode bytes (Format v6).
pub mod arg_mode {
    pub const OMITTED: u8 = 0;
    pub const PRESENT: u8 = 1;
    pub const HANDLE: u8 = 2;
    pub const MIXED: u8 = 3;
}

/// Nested value mode bytes inside mixed-mode trees (Format v6).
pub mod value_mode {
    pub const INLINE: u8 = 0;
    pub const HANDLE: u8 = 1;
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
    pub(crate) fn get(&self, index: usize) -> Option<&u8> {
        self.as_slice().get(index)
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

    fn fail(&mut self, error: EncodeError) {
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

    /// The byte at `at`, if written.
    pub(crate) fn byte_at(&self, at: usize) -> Option<u8> {
        self.buf.get(at).copied()
    }

    /// Replaces `remove` bytes at `at` with `bytes`.
    pub(crate) fn splice(&mut self, at: usize, remove: usize, bytes: &[u8]) {
        self.buf.splice(at, remove, bytes);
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

    /// The presence byte of a passed argument.
    #[inline]
    pub fn present(&mut self) {
        self.buf.push(1);
    }

    /// The presence byte of an omitted argument (the function uses its default).
    #[inline]
    pub fn absent(&mut self) {
        self.buf.push(arg_mode::OMITTED);
    }

    /// Top-level handle-reference argument (`ARG_HANDLE` + u64 handle id).
    #[inline]
    pub fn arg_handle(&mut self, handle: &Handle) {
        self.buf.push(arg_mode::HANDLE);
        self.handle(handle);
    }

    /// Top-level mixed-tree argument prefix (`ARG_MIXED`).
    #[inline]
    pub fn arg_mixed(&mut self) {
        self.buf.push(arg_mode::MIXED);
    }

    /// Mixed-mode inline value prefix (`VALUE_INLINE`).
    #[inline]
    pub fn value_inline(&mut self) {
        self.buf.push(value_mode::INLINE);
    }

    /// Mixed-mode handle value (`VALUE_HANDLE` + u64 handle id).
    #[inline]
    pub fn value_handle(&mut self, handle: &Handle) {
        self.buf.push(value_mode::HANDLE);
        self.handle(handle);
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

    pub(crate) fn linked(&self) -> &'a Linked {
        self.linked
    }

    pub(crate) fn linked_arc(&self) -> &'a Arc<Linked> {
        self.linked
    }

    pub(crate) fn record(&mut self, error: EncodeError) {
        self.fail(error);
    }
}

/// Reads result bytes (library → host).
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    linked: &'a Arc<Linked>,
    /// The declared type of the value being read, where generated code
    /// cannot know the library's member order (a thrown value).
    declared: Option<&'a super::value::DescribedTy>,
    /// Handles already read from these bytes by another reader (a thrown
    /// value is read twice): one owner per encoded handle occurrence
    /// (keyed by wire byte offset and handle id), shared between passes.
    handles: Option<&'a std::cell::RefCell<std::collections::HashMap<(usize, u64), Handle>>>,
    /// A presence byte the bytes do not hold, read as present once at this
    /// position ([`Reader::present_next`]).
    present_at: Option<usize>,
    present_armed: bool,
}

impl<'a> Reader<'a> {
    #[doc(hidden)]
    pub fn new(buf: &'a [u8], linked: &'a Arc<Linked>) -> Self {
        Self {
            buf,
            pos: 0,
            linked,
            declared: None,
            handles: None,
            present_at: None,
            present_armed: false,
        }
    }

    /// The next byte read is a presence byte that says present, though the
    /// bytes do not hold it: an optional arm of a generic union (`T | string`
    /// with `T = Option<i64>`) reads its own presence byte, which the union's
    /// one presence byte stood for. Reading from here again (a `seek` back)
    /// sees it again.
    #[doc(hidden)]
    pub fn present_next(&mut self) {
        self.present_at = Some(self.pos);
        self.present_armed = true;
    }

    /// Shares the handles read with every reader given the same table.
    pub(crate) fn with_handles(
        mut self,
        handles: &'a std::cell::RefCell<std::collections::HashMap<(usize, u64), Handle>>,
    ) -> Self {
        self.handles = Some(handles);
        self
    }

    pub(crate) fn with_declared(mut self, ty: Option<&'a super::value::DescribedTy>) -> Self {
        self.declared = ty;
        self
    }

    /// Which arm, and which of that arm's own flat members, the library's
    /// member `index` of the declared union is. `arms` holds each arm's
    /// members as shapes. The library lists a throws union in its own
    /// order (not the source's), so the member is matched by type.
    ///
    /// A member that reaches a class or enum the library defines
    /// differently than the SDK is an error, never a value.
    ///
    /// `path` is where the union sits inside the declared type: `e` a
    /// list element, `v` a map value, `tN.` tuple slot N.
    pub fn member_arm(
        &self,
        index: u32,
        path: &str,
        arms: &[&[&str]],
    ) -> Result<Option<(usize, u32)>, DecodeError> {
        let Some(member) = self.member_at(index, path) else {
            return Ok(None);
        };
        let mut reached = Vec::new();
        super::check::mentions(member, &mut reached);
        if let Some(reason) = self.linked.reached_type_error(reached) {
            return Err(DecodeError::TypeMismatch { reason });
        }
        Ok(arms.iter().enumerate().find_map(|(k, shapes)| {
            shapes.iter().enumerate().find_map(|(j, shape)| {
                let ty = super::check::parse_ty(shape)?;
                super::check::same(member, &ty, self.linked)
                    .then(|| (k, u32::try_from(j).unwrap_or(u32::MAX)))
            })
        }))
    }

    /// The value of the library's member `index` of the declared union at
    /// `path`, read in that member's typed form (a literal member reads
    /// nothing and is its value): for a Rust type that keeps a scalar
    /// member (`("a" | string)[]` is `Vec<String>`).
    pub fn member_value(
        &mut self,
        index: u32,
        path: &str,
    ) -> Result<Option<super::Value>, DecodeError> {
        let Some(member) = self.member_at(index, path) else {
            return Ok(None);
        };
        super::value::decode_typed(self, member).map(Some)
    }

    /// The declared union member `index` at `path` (see [`member_arm`]).
    ///
    /// [`member_arm`]: Self::member_arm
    fn member_at(&self, index: u32, path: &str) -> Option<&'a super::value::DescribedTy> {
        use super::value::DescribedTy as D;
        fn strip(ty: &D) -> &D {
            match ty {
                D::Optional(inner) => inner.as_ref(),
                other => other,
            }
        }
        let mut declared = self.declared?;
        let mut rest = path;
        while let Some(c) = rest.chars().next() {
            rest = &rest[1..];
            declared = match (c, strip(declared)) {
                ('e', D::List(inner)) => inner,
                ('v', D::Map(_, value)) => value,
                ('t', D::Tuple(items)) => {
                    let (n, after) = rest.split_once('.')?;
                    rest = after;
                    n.parse::<usize>().ok().and_then(|n| items.get(n))?
                }
                _ => return None,
            };
        }
        let D::Union(members) = strip(declared) else {
            return None;
        };
        members.get(index as usize)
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
        if self.present_armed && self.present_at == Some(self.pos) {
            self.present_armed = false;
            return Ok(1);
        }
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
        Ok(match self.handles {
            Some(handles) => handles
                .borrow_mut()
                .entry((pos, id))
                .or_insert_with(|| Handle::new(id, load, release))
                .clone(),
            None => Handle::new(id, load, release),
        })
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
    pub fn string(&mut self) -> Result<String, DecodeError> {
        let bytes = self.byte_slice()?;
        match std::str::from_utf8(bytes) {
            Ok(s) => Ok(s.to_owned()),
            Err(_) => Err(DecodeError::InvalidUtf8),
        }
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

    pub(crate) fn linked(&self) -> &'a Linked {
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
        if self.present_at == Some(self.pos) {
            self.present_armed = true;
        }
    }
}
