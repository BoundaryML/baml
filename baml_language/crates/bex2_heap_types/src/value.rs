use core::marker::PhantomData;

use bitflags::bitflags;

use crate::{Object, ThinPtr, TruncatedTypeTag};

/// Unsynchronized access.
/// Accessors may either have a single mutable reference or any number of immutable references.
///
/// A value is made by the function of its kind and read by the getter of its
/// kind, so a tag is never paired with a payload of another kind.
///
/// `Value` is intentionally `!Send + !Sync`: a raw `Value` may carry an
/// unrooted GC heap pointer that must not cross OS threads outside a GC-traced
/// slot (`SharedValue`, root stack, or `BexTask` transfer state).
#[derive(Clone, Copy, Debug)]
#[repr(C, align(16))]
pub struct Value {
    header: ValueHeader,
    payload: ValuePayload,
    // Marks `Value` as `!Send + !Sync` with zero layout impact (still 16B, align 16).
    _not_send: PhantomData<*mut ()>,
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

/// The second word of a [`Value`]: what it holds, or the address of what it
/// points at. Which of those is for the [`ValueHeader`] beside it to say.
///
/// A whole word whatever the value holds, and not a union of the kinds of
/// payload: every byte of a value is then initialized, which reading it as
/// two words requires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct ValuePayload(u64);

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
        const IS_PANIC = 1 << 6;
        const BUSY = 1 << 7;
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

    pub const fn int(value: i64) -> Self {
        Self::of(TruncatedTypeTag::INT, value.cast_unsigned())
    }

    pub const fn float(value: f64) -> Self {
        Self::of(TruncatedTypeTag::FLOAT, value.to_bits())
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

    pub const fn type_tag(self) -> TruncatedTypeTag {
        self.header.type_tag
    }

    pub const fn is_object(self) -> bool {
        self.header.type_tag.is_object()
    }

    pub const fn is_panic(self) -> bool {
        self.header.flags.contains(ValueHeaderFlags::IS_PANIC)
    }

    #[must_use]
    pub const fn with_panic(mut self) -> Self {
        self.header.flags = self.header.flags.union(ValueHeaderFlags::IS_PANIC);
        self
    }

    pub fn is_null(self) -> bool {
        self.header.type_tag == TruncatedTypeTag::NULL
    }

    pub fn is_omitted(self) -> bool {
        self.header.type_tag == TruncatedTypeTag::OMITTED
    }

    /// `None` if this is not a `bool`.
    pub fn as_boolean(self) -> Option<bool> {
        (self.header.type_tag == TruncatedTypeTag::BOOL).then_some(self.payload.0 != 0)
    }

    /// `None` if this is not an `int`.
    pub fn as_int(self) -> Option<i64> {
        (self.header.type_tag == TruncatedTypeTag::INT).then_some(self.payload.0.cast_signed())
    }

    /// `None` if this is not a `float`.
    pub fn as_float(self) -> Option<f64> {
        (self.header.type_tag == TruncatedTypeTag::FLOAT).then_some(f64::from_bits(self.payload.0))
    }

    /// The object this value points at, or `None` if it is an immediate.
    #[expect(unsafe_code)]
    pub fn as_ptr(self) -> Option<ThinPtr<Object>> {
        // SAFETY: a `Value` whose tag is not an immediate was made by
        // `Self::object`, compiled code, or `Self::from_words` upholding the
        // same invariant, so its payload is the address of an object.
        self.is_object().then(|| unsafe { self.as_object() })
    }

    /// What this points at.
    ///
    /// # Safety
    ///
    /// This was made by [`Self::object`], or by compiled code as a value that
    /// points at an object.
    #[expect(unsafe_code)]
    pub unsafe fn as_object(self) -> ThinPtr<Object> {
        let address = usize::try_from(self.payload.0)
            .unwrap_or_else(|_| unreachable!("an address is no wider than a word"));
        // SAFETY: by the caller's contract the payload is the address of an
        // object, which is not null.
        unsafe {
            ThinPtr::from_addr(::core::ptr::NonNull::new_unchecked(
                ::core::ptr::with_exposed_provenance_mut(address),
            ))
        }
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
            payload: ValuePayload(payload),
            _not_send: PhantomData,
        }
    }

    /// The two words of a value, as compiled code passes one: each in a
    /// register of its own.
    pub const fn to_parts(self) -> (ValueHeader, ValuePayload) {
        (self.header, self.payload)
    }

    /// # Safety
    ///
    /// The header is one a value of the payload's kind has.
    #[expect(unsafe_code)]
    pub const unsafe fn from_parts(header: ValueHeader, payload: ValuePayload) -> Self {
        Self {
            header,
            payload,
            _not_send: PhantomData,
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

// Verify at compile time that `Value` is neither `Send` nor `Sync` (`NB-91`).
// Uses trait-resolution ambiguity: if `Value` ever implemented `Send` or `Sync`,
// the inherent `Check<Value>::NOT_SEND` / `NOT_SYNC` lookup below would fail to
// compile with an ambiguity error against the blanket impl.
const _: () = {
    trait NotSend {
        const IS_NOT_SEND: bool = true;
    }
    impl<T: ?Sized> NotSend for T {}
    #[allow(dead_code)]
    trait IsSend {
        const IS_NOT_SEND: bool = false;
    }
    impl<T: Send + ?Sized> IsSend for T {}

    trait NotSync {
        const IS_NOT_SYNC: bool = true;
    }
    impl<T: ?Sized> NotSync for T {}
    #[allow(dead_code)]
    trait IsSync {
        const IS_NOT_SYNC: bool = false;
    }
    impl<T: Sync + ?Sized> IsSync for T {}

    struct Check<T>(PhantomData<T>);
    impl<T: NotSend> Check<T> {
        const ASSERT_NOT_SEND: () = assert!(<T as NotSend>::IS_NOT_SEND);
    }
    impl<T: NotSync> Check<T> {
        const ASSERT_NOT_SYNC: () = assert!(<T as NotSync>::IS_NOT_SYNC);
    }
    #[allow(dead_code)]
    const fn check_not_send_sync() {
        let () = Check::<Value>::ASSERT_NOT_SEND;
        let () = Check::<Value>::ASSERT_NOT_SYNC;
    }
    // Directly exercise ambiguity: `<Value>::IS_NOT_SEND` is unambiguous iff
    // `Value: !Send` (otherwise both `NotSend` and `IsSend` match!).
    const _: bool = <Value>::IS_NOT_SEND;
    const _: bool = <Value>::IS_NOT_SYNC;
};

// Rust tests: the words of a value cannot be observed from BAML.
#[cfg(test)]
mod tests {
    use std::{mem, ptr::NonNull};

    use super::Value;
    use crate::{Object, SharedValue, ThinPtr, TruncatedTypeTag};

    #[test]
    fn a_value_is_read_as_the_kind_it_was_made() {
        assert!(Value::null().is_null());
        assert!(Value::omitted().is_omitted());
        assert_eq!(Value::boolean(true).as_boolean(), Some(true));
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

    #[test]
    #[expect(unsafe_code)]
    fn panic_flag_and_object_ptr() {
        assert!(Value::NULL.is_null());
        assert!(Value::OMITTED.is_omitted());
        assert!(!Value::int(42).is_object());
        assert!(Value::int(42).as_ptr().is_none());
        assert!(!Value::NULL.is_panic());
        assert!(Value::NULL.with_panic().is_panic());

        let mut target = [0_u64; 2];
        // SAFETY: a `ThinPtr` is a transparent wrapper of the address.
        let object = unsafe {
            mem::transmute::<NonNull<[u64; 2]>, ThinPtr<Object>>(NonNull::from(&mut target))
        };
        let tag = TruncatedTypeTag::from_raw(5);
        assert!(tag.is_object());
        assert!(!tag.is_immediate());
        // SAFETY: `tag` is an object tag paired with an object address.
        let value = unsafe { Value::object(tag, object) };
        assert!(value.is_object());
        assert_eq!(value.type_tag(), tag);
        assert_eq!(value.as_ptr(), Some(object));
    }
}
