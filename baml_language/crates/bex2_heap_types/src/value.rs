use core::marker::PhantomData;

use bitflags::bitflags;

use crate::{Object, ThinPtr, TruncatedTypeTag};

#[derive(Clone, Copy, Debug)]
#[repr(C, align(16))]
pub struct Value {
    header: ValueHeader,
    payload: u64,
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

    #[inline]
    pub const fn null() -> Self {
        Self::of(TruncatedTypeTag::NULL, 0)
    }

    #[inline]
    pub const fn omitted() -> Self {
        Self::of(TruncatedTypeTag::OMITTED, 0)
    }

    #[inline]
    pub const fn boolean(value: bool) -> Self {
        Self::of(TruncatedTypeTag::BOOL, value as u64)
    }

    #[inline]
    pub const fn int(value: i64) -> Self {
        Self::of(TruncatedTypeTag::INT, value.cast_unsigned())
    }

    #[inline]
    pub const fn float(value: f64) -> Self {
        Self::of(TruncatedTypeTag::FLOAT, value.to_bits())
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn object(type_tag: TruncatedTypeTag, object: ThinPtr<Object>) -> Self {
        Self::of(type_tag, object.addr().as_ptr().expose_provenance() as u64)
    }

    #[inline]
    pub const fn header(self) -> ValueHeader {
        self.header
    }

    #[inline]
    pub const fn type_tag(self) -> TruncatedTypeTag {
        self.header.type_tag
    }

    #[inline]
    pub const fn is_object(self) -> bool {
        self.header.type_tag.is_object()
    }

    #[inline]
    pub const fn is_panic(self) -> bool {
        self.header.flags.contains(ValueHeaderFlags::IS_PANIC)
    }

    #[inline]
    #[must_use]
    pub const fn with_panic(mut self) -> Self {
        self.header.flags = self.header.flags.union(ValueHeaderFlags::IS_PANIC);
        self
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.header.type_tag == TruncatedTypeTag::NULL
    }

    #[inline]
    pub fn is_omitted(self) -> bool {
        self.header.type_tag == TruncatedTypeTag::OMITTED
    }

    #[inline]
    pub fn as_boolean(self) -> Option<bool> {
        (self.header.type_tag == TruncatedTypeTag::BOOL).then_some(self.payload != 0)
    }

    #[inline]
    pub fn as_int(self) -> Option<i64> {
        (self.header.type_tag == TruncatedTypeTag::INT).then_some(self.payload.cast_signed())
    }

    #[inline]
    pub fn as_float(self) -> Option<f64> {
        (self.header.type_tag == TruncatedTypeTag::FLOAT).then_some(f64::from_bits(self.payload))
    }

    #[inline]
    #[expect(unsafe_code)]
    pub fn as_ptr(self) -> Option<ThinPtr<Object>> {
        self.is_object().then(|| unsafe { self.as_object() })
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn as_object(self) -> ThinPtr<Object> {
        let address = usize::try_from(self.payload)
            .unwrap_or_else(|_| unreachable!("an address is no wider than a word"));
        unsafe {
            ThinPtr::from_addr(::core::ptr::NonNull::new_unchecked(
                ::core::ptr::with_exposed_provenance_mut(address),
            ))
        }
    }

    pub(crate) const BUSY_WORD: u64 = {
        let mut header = [0; 8];
        header[::core::mem::offset_of!(ValueHeader, flags)] = ValueHeaderFlags::BUSY.bits();
        u64::from_ne_bytes(header)
    };

    #[inline]
    const fn of(type_tag: TruncatedTypeTag, payload: u64) -> Self {
        Self {
            header: ValueHeader {
                type_tag,
                payload: [0; 3],
                flags: ValueHeaderFlags::empty(),
            },
            payload,
            _not_send: PhantomData,
        }
    }

    #[inline]
    #[expect(unsafe_code)]
    pub const fn to_words(self) -> [u64; 2] {
        unsafe { ::core::mem::transmute::<Self, [u64; 2]>(self) }
    }

    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn from_words(words: [u64; 2]) -> Self {
        unsafe { ::core::mem::transmute::<[u64; 2], Self>(words) }
    }
}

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
    const _: bool = <Value>::IS_NOT_SEND;
    const _: bool = <Value>::IS_NOT_SYNC;
};

#[cfg(test)]
mod tests {
    use std::ptr::NonNull;

    use super::Value;
    use crate::{SharedValue, ThinPtr, TruncatedTypeTag};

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
        let object = unsafe { ThinPtr::from_addr(NonNull::from(&mut target).cast()) };
        let value = unsafe { Value::object(TruncatedTypeTag::OMITTED, object) };
        assert_eq!(value.to_words()[1], object.addr().as_ptr() as u64);
        assert_eq!(unsafe { value.as_object() }, object);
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
        let object = unsafe { ThinPtr::from_addr(NonNull::from(&mut target).cast()) };
        let tag = TruncatedTypeTag::from_raw(5);
        assert!(tag.is_object());
        assert!(!tag.is_immediate());
        let value = unsafe { Value::object(tag, object) };
        assert!(value.is_object());
        assert_eq!(value.type_tag(), tag);
        assert_eq!(value.as_ptr(), Some(object));
    }
}
