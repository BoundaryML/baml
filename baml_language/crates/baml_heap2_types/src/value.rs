use core::fmt;

use bitflags::bitflags;

use crate::{Object, ThinPtr, TruncatedTypeTag, tag};

/// Mask for bits `0..31` (dense `TruncatedTypeTag`, no shift).
pub const TYPE_ID_MASK: usize = 0xFFFF_FFFF;

/// Bit 59 of the 64-bit value header: signals an exception was thrown.
pub const THROWN_BIT: usize = 1usize << 59;

/// Bit 62 of the 64-bit value header: marks an instance of a panic class.
pub const PANIC_BIT: usize = 1usize << 62;

/// Bit 63 of the 64-bit value header: busy flag for `SlotSync::BusyBit`.
pub const BUSY_BIT: usize = 1usize << 63;

/// Unsynchronized access.
/// Accessors may either have a single mutable reference or any number of immutable references.
///
/// A value is made by the function of its kind and read by the getter of its
/// kind, so a tag is never paired with a payload of another kind.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
pub struct Value {
    pub(crate) header: ValueHeader,
    // A whole word whatever the value holds, and not a union of the kinds of
    // payload: every byte of a value is then initialized, which reading it as
    // two words requires.
    pub(crate) payload: u64,
}
const _: () = assert!(::core::mem::size_of::<Value>() == 16);
const _: () = assert!(::core::mem::align_of::<Value>() == 16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(8))]
pub struct ValueHeader {
    type_tag: TruncatedTypeTag,
    payload: [u8; 3],
    flags: ValueHeaderFlags,
}
const _: () = assert!(::core::mem::size_of::<ValueHeader>() == 8);

impl ValueHeader {
    pub const fn type_tag(self) -> TruncatedTypeTag {
        self.type_tag
    }

    pub const fn flags(self) -> ValueHeaderFlags {
        self.flags
    }
}

bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct ValueHeaderFlags: u8 {
        /// Bit 59 of the 64-bit header word (`THROWN_BIT`).
        const THROWN = 1 << 3;
        /// Bit 62 of the 64-bit header word (`PANIC_BIT`).
        const IS_PANIC = 1 << 6;
        /// Bit 63 of the 64-bit header word (`BUSY_BIT`).
        const BUSY = 1 << 7;
    }
}

const _: () = {
    let shift = ::core::mem::offset_of!(ValueHeader, flags) * 8;
    assert!((ValueHeaderFlags::THROWN.bits() as usize) << shift == THROWN_BIT);
    assert!((ValueHeaderFlags::IS_PANIC.bits() as usize) << shift == PANIC_BIT);
    assert!((ValueHeaderFlags::BUSY.bits() as usize) << shift == BUSY_BIT);
};

impl Default for Value {
    #[inline]
    fn default() -> Self {
        Self::NULL
    }
}

impl PartialEq for Value {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.to_words() == other.to_words()
    }
}

impl Eq for Value {}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Value")
            .field("header", &self.header)
            .field("payload", &format_args!("{:#x}", self.payload))
            .finish()
    }
}

impl Value {
    pub const NULL: Self = Self::null();
    pub const OMITTED: Self = Self::omitted();

    pub const fn null() -> Self {
        Self::of(TruncatedTypeTag::NULL, 0)
    }

    pub const fn omitted() -> Self {
        Self::of(TruncatedTypeTag::OMITTED, 0)
    }

    pub const fn boolean(value: bool) -> Self {
        Self::of(TruncatedTypeTag::BOOL, value as u64)
    }

    pub const fn bool(value: bool) -> Self {
        Self::boolean(value)
    }

    pub const fn int(value: i64) -> Self {
        Self::of(TruncatedTypeTag::INT, value.cast_unsigned())
    }

    pub const fn float(value: f64) -> Self {
        Self::of(TruncatedTypeTag::FLOAT, value.to_bits())
    }

    /// Creates a heap-pointer value from a dense tag and raw pointer.
    #[inline]
    pub fn ptr(tag_id: u32, p: *const ()) -> Self {
        debug_assert!(tag::is_heap_tag(tag_id));
        Self::of(
            TruncatedTypeTag::from_raw(tag_id),
            p.expose_provenance() as u64,
        )
    }

    /// Creates a heap-pointer value from a dense tag and raw byte pointer.
    #[inline]
    pub fn from_ptr(tag_id: u32, p: *const u8) -> Self {
        Self::ptr(tag_id, p.cast())
    }

    /// A value that points at an object.
    ///
    /// # Safety
    ///
    /// `type_tag` is the tag of what `object` points at, and not that of a
    /// value that holds no pointer.
    #[expect(unsafe_code)]
    pub unsafe fn object(type_tag: TruncatedTypeTag, object: ThinPtr<Object>) -> Self {
        // Exposed, because the address is a plain word from here on: compiled
        // code reads it as one, and `Self::as_object` makes a pointer of it
        // again.
        Self::of(type_tag, object.addr().as_ptr().expose_provenance() as u64)
    }

    pub const fn header(self) -> ValueHeader {
        self.header
    }

    pub const fn type_id(self) -> u32 {
        self.header.type_tag.raw()
    }

    pub const fn is_null(self) -> bool {
        self.header.type_tag.raw() == tag::NULL
    }

    pub const fn is_omitted(self) -> bool {
        self.header.type_tag.raw() == tag::OMITTED
    }

    pub const fn is_heap_ptr(self) -> bool {
        tag::is_heap_tag(self.type_id())
    }

    pub const fn is_string(self) -> bool {
        tag::is_string_tag(self.type_id())
    }

    pub const fn is_panic(self) -> bool {
        self.header.flags.contains(ValueHeaderFlags::IS_PANIC)
    }

    #[must_use]
    pub const fn with_panic(mut self) -> Self {
        self.header.flags = self.header.flags.union(ValueHeaderFlags::IS_PANIC);
        self
    }

    pub const fn is_thrown(self) -> bool {
        self.header.flags.contains(ValueHeaderFlags::THROWN)
    }

    #[must_use]
    pub const fn with_thrown(mut self) -> Self {
        self.header.flags = self.header.flags.union(ValueHeaderFlags::THROWN);
        self
    }

    /// `None` if this is not a `bool`.
    pub const fn as_boolean(self) -> Option<bool> {
        if self.header.type_tag.raw() == tag::BOOL {
            Some(self.payload != 0)
        } else {
            None
        }
    }

    /// Alias for [`Self::as_boolean`].
    pub const fn as_bool(self) -> Option<bool> {
        self.as_boolean()
    }

    /// `None` if this is not an `int`.
    pub const fn as_int(self) -> Option<i64> {
        if self.header.type_tag.raw() == tag::INT {
            Some(self.payload.cast_signed())
        } else {
            None
        }
    }

    /// `None` if this is not a `float`.
    pub const fn as_float(self) -> Option<f64> {
        if self.header.type_tag.raw() == tag::FLOAT {
            Some(f64::from_bits(self.payload))
        } else {
            None
        }
    }

    /// Extracts the raw object pointer if this value is a heap pointer.
    #[inline]
    pub const fn as_ptr(self) -> Option<*mut u8> {
        if self.is_heap_ptr() {
            Some(self.as_ptr_unchecked())
        } else {
            None
        }
    }

    /// Extracts the payload word as a raw pointer without checking the tag.
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a word is 64 bits on every target this crate is built for"
    )]
    pub const fn as_ptr_unchecked(self) -> *mut u8 {
        self.payload as usize as *mut u8
    }

    /// What this points at.
    ///
    /// # Safety
    ///
    /// This was made by [`Self::object`], or by compiled code as a value that
    /// points at an object.
    #[expect(unsafe_code)]
    pub unsafe fn as_object(self) -> ThinPtr<Object> {
        let address = usize::try_from(self.payload)
            .unwrap_or_else(|_| unreachable!("an address is no wider than a word"));
        // SAFETY: by the caller's contract the payload is the address of an
        // object, which is not null.
        unsafe {
            ThinPtr::from_addr(::core::ptr::NonNull::new_unchecked(
                ::core::ptr::with_exposed_provenance_mut(address),
            ))
        }
    }

    /// Returns the raw 64-bit header word.
    #[inline]
    pub const fn raw_header(self) -> u64 {
        self.to_words()[0]
    }

    /// Returns the raw 64-bit payload word.
    #[inline]
    pub const fn raw_payload(self) -> u64 {
        self.payload
    }

    /// Splits this value into raw `(header, payload)` scalar words for C-ABI calls.
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a word is 64 bits on every target this crate is built for"
    )]
    pub const fn to_parts(self) -> (usize, usize) {
        let [hdr, pay] = self.to_words();
        (hdr as usize, pay as usize)
    }

    /// Constructs a [`Value`] from raw `(header, payload)` scalar words across the C ABI.
    #[inline]
    #[expect(unsafe_code)]
    pub const fn from_parts(hdr: usize, pay: usize) -> Self {
        // SAFETY: every bit pattern is a valid `Value` representation (header + payload words).
        unsafe { Self::from_words([hdr as u64, pay as u64]) }
    }

    /// Packs this [`Value`] into a little-endian `u128` (`header` in low 64 bits, `payload` in high 64 bits).
    #[inline]
    pub const fn to_u128(self) -> u128 {
        let [hdr, pay] = self.to_words();
        (hdr as u128) | ((pay as u128) << 64)
    }

    /// Unpacks a little-endian `u128` (`header` in low 64 bits, `payload` in high 64 bits) into a [`Value`].
    #[inline]
    #[expect(
        unsafe_code,
        clippy::cast_possible_truncation,
        reason = "splitting a u128 into low/high u64 words"
    )]
    pub const fn from_u128(raw: u128) -> Self {
        // SAFETY: every bit pattern is a valid header + payload pair.
        unsafe { Self::from_words([raw as u64, (raw >> 64) as u64]) }
    }

    /// The header word of a slot that a worker holds: only the
    /// [`BUSY`](ValueHeaderFlags::BUSY) flag.
    pub(crate) const BUSY_WORD: u64 = {
        let mut header = [0; 8];
        header[::core::mem::offset_of!(ValueHeader, flags)] = ValueHeaderFlags::BUSY.bits();
        u64::from_ne_bytes(header)
    };

    const fn of(type_tag: TruncatedTypeTag, payload: u64) -> Self {
        Self {
            header: ValueHeader {
                type_tag,
                payload: [0; 3],
                flags: ValueHeaderFlags::empty(),
            },
            payload,
        }
    }

    /// The header word, then the payload word.
    #[expect(unsafe_code)]
    pub const fn to_words(self) -> [u64; 2] {
        // SAFETY: a value is sixteen bytes with no padding, and both of its
        // fields are initialized whatever it holds.
        unsafe { ::core::mem::transmute::<Self, [u64; 2]>(self) }
    }

    /// # Safety
    ///
    /// The header is one a value of the payload's kind has.
    #[expect(unsafe_code)]
    pub const unsafe fn from_words(words: [u64; 2]) -> Self {
        // SAFETY: every bit pattern is a header and a payload; that the two
        // belong together is the caller's contract.
        unsafe { ::core::mem::transmute::<[u64; 2], Self>(words) }
    }
}

// A value is shared between workers and handed from one to another: nothing
// in it is tied to a thread.
const _: fn() = || {
    fn sent_and_shared<T: Send + Sync>() {}
    sent_and_shared::<Value>();
};

// Rust tests: the words of a value cannot be observed from BAML.
#[cfg(test)]
mod tests {
    use std::{mem, ptr::NonNull};

    use super::{BUSY_BIT, PANIC_BIT, THROWN_BIT, Value};
    use crate::{Object, SharedValue, ThinPtr, TruncatedTypeTag, tag};

    #[test]
    fn a_value_is_read_as_the_kind_it_was_made() {
        assert!(Value::null().is_null());
        assert!(Value::NULL.is_null());
        assert!(Value::omitted().is_omitted());
        assert!(Value::OMITTED.is_omitted());
        assert_eq!(Value::boolean(true).as_boolean(), Some(true));
        assert_eq!(Value::bool(false).as_bool(), Some(false));
        assert_eq!(Value::int(-7).as_int(), Some(-7));
        assert_eq!(Value::float(-0.5).as_float(), Some(-0.5));

        assert_eq!(Value::int(1).as_boolean(), None);
        assert_eq!(Value::float(1.0).as_int(), None);
        assert_eq!(Value::boolean(false).as_float(), None);
        assert!(!Value::int(0).is_null());
    }

    #[test]
    fn every_byte_of_a_value_is_written_whatever_it_holds() {
        // Under Miri each of these fails on a byte left uninitialized.
        assert_eq!(Value::null().to_words(), [0, 0]);
        assert_eq!(Value::boolean(true).to_words()[1], 1);
        assert_eq!(Value::int(-1).to_words()[1], u64::MAX);
        assert_eq!(Value::float(1.0).to_words()[1], 1.0_f64.to_bits());
        assert_eq!(Value::omitted().to_words()[1], 0);
    }

    #[test]
    fn value_flags_and_parts_roundtrip() {
        let mut target = [0_u64; 2];
        let ptr = (&raw mut target).cast::<()>();
        let v = Value::ptr(tag::INSTANCE, ptr).with_panic();
        assert!(v.is_heap_ptr());
        assert!(v.is_panic());
        assert!(!v.is_thrown());
        assert_eq!(v.type_id(), tag::INSTANCE);
        assert_eq!(v.raw_header() & (PANIC_BIT as u64), PANIC_BIT as u64);
        assert_eq!(v.raw_header() & (BUSY_BIT as u64), 0);
        assert_eq!(v.as_ptr_unchecked(), ptr.cast::<u8>());

        let thrown = v.with_thrown();
        assert!(thrown.is_thrown());
        assert_eq!(thrown.raw_header() & (THROWN_BIT as u64), THROWN_BIT as u64);

        let (h, p) = thrown.to_parts();
        assert_eq!(Value::from_parts(h, p), thrown);
        assert_eq!(Value::from_u128(thrown.to_u128()), thrown);
        assert_eq!(Value::default(), Value::NULL);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_value_that_points_at_an_object_gives_the_pointer_back() {
        let mut target = [0_u64; 2];
        // SAFETY: a `ThinPtr` is a transparent wrapper of the address.
        let object = unsafe {
            mem::transmute::<NonNull<[u64; 2]>, ThinPtr<Object>>(NonNull::from(&mut target))
        };
        // SAFETY: nothing here reads what the tag says the object is.
        let value = unsafe { Value::object(TruncatedTypeTag::OMITTED, object) };
        assert_eq!(value.to_words()[1], object.addr().as_ptr() as u64);
        // SAFETY: made by `Value::object` above.
        assert_eq!(unsafe { value.as_object() }, object);
        // SAFETY: as above, after a trip through a slot.
        assert_eq!(unsafe { SharedValue::new(value).get().as_object() }, object);
    }
}
