use std::marker::PhantomData;

use bex2_heap_types::Value;

#[derive(Clone, Copy, Debug)]
pub struct NoGc<'h> {
    _marker: PhantomData<&'h ()>,
}

const _: () = assert!(std::mem::size_of::<NoGc<'_>>() == 0);

impl NoGc<'_> {
    #[inline]
    #[must_use]
    pub const unsafe fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

pub struct StwGuard<'stw> {
    _marker: PhantomData<&'stw mut ()>,
}

const _: () = assert!(std::mem::size_of::<StwGuard<'_>>() == 0);

impl StwGuard<'_> {
    #[inline]
    #[must_use]
    pub(crate) const unsafe fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
pub struct ImmediateValue(Value);

const _: () = assert!(std::mem::size_of::<ImmediateValue>() == std::mem::size_of::<Value>());

impl ImmediateValue {
    pub const NULL: Self = Self(Value::NULL);
    pub const OMITTED: Self = Self(Value::OMITTED);

    #[inline]
    pub const fn boolean(v: bool) -> Self {
        Self(Value::boolean(v))
    }

    #[inline]
    pub const fn int(v: i64) -> Self {
        Self(Value::int(v))
    }

    #[inline]
    pub const fn float(v: f64) -> Self {
        Self(Value::float(v))
    }

    #[inline]
    pub const fn try_from_value(val: Value) -> Option<Self> {
        if val.is_object() {
            None
        } else {
            Some(Self(val))
        }
    }

    #[inline]
    pub const fn into_value(self) -> Value {
        self.0
    }
}
