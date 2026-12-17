//! What a Rust function can raise.

use std::fmt;

use super::{
    BamlBytes, BamlStr, BamlType, BigInt, Bytes, Depth, Expected, IntoBaml, Json, ReadOwned, Roots,
    Str,
};
use crate::{
    __glue::{self, RawVal},
    ffi,
};

/// Why a BAML function that Rust called did not return.
///
/// The generated crate has its own `Throws`, which this converts into.
#[derive(Debug)]
pub enum CallError<E = !> {
    /// The function threw its declared error.
    Error(E),
    Panic(Panic),
}

/// An error class, or the generated enum of several.
///
/// # Safety
/// `catch` must accept every value the BAML type allows, or panic, and `throw`
/// must return such a value.
pub unsafe trait Thrown: Sized + Send + 'static {
    /// # Safety
    /// `raw` must be a live value, and the collector must not run. `roots` must
    /// belong to the async operation that caught it.
    unsafe fn catch(raw: RawVal, roots: Roots) -> Self;

    /// # Safety
    /// As for [`IntoBaml::encode`].
    unsafe fn throw(self, roots: Roots) -> RawVal;
}

unsafe impl<T: ReadOwned<T> + IntoBaml<T> + BamlType + Send> Thrown for T {
    unsafe fn catch(raw: RawVal, _roots: Roots) -> Self {
        unsafe { ReadOwned::read(raw, Depth::START) }
    }

    unsafe fn throw(self, roots: Roots) -> RawVal {
        unsafe { IntoBaml::encode(self, roots, Expected::UNKNOWN) }
    }
}

/// Strings and bytes have another name in Rust than as a BAML type.
macro_rules! thrown_as {
    ($($value:ty => $ty:ty;)*) => {$(
        unsafe impl Thrown for $value {
            unsafe fn catch(raw: RawVal, _roots: Roots) -> Self {
                unsafe { ReadOwned::<$ty>::read(raw, Depth::START) }
            }

            unsafe fn throw(self, roots: Roots) -> RawVal {
                unsafe { IntoBaml::<$ty>::encode(self, roots, Expected::UNKNOWN) }
            }
        }
    )*};
}

thrown_as! {
    BamlStr => Str;
    BamlBytes => Bytes;
}

/// An error of a type that Rust cannot describe, such as that of a callback
/// that `throws E`. All you can do is return it from the function that caught it.
pub struct AnyError(Caught);

impl fmt::Debug for AnyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an error of a BAML function")
    }
}

unsafe impl Thrown for AnyError {
    unsafe fn catch(raw: RawVal, roots: Roots) -> Self {
        unsafe { Self(Caught::new(roots, roots.hold(raw))) }
    }

    unsafe fn throw(self, roots: Roots) -> RawVal {
        unsafe { self.0.get(roots) }
            .expect("an `AnyError` can only be thrown by the function that caught it")
    }
}

/// What a BAML function raised, in the table of the Rust function that called it.
struct Caught {
    op: u64,
    slot: u32,
}

impl Caught {
    /// # Safety
    /// `roots` must belong to an async operation, and keep `slot` until it ends.
    unsafe fn new(roots: Roots, slot: u32) -> Self {
        let op = unsafe { ffi::baml_native_rt_async_id(roots.op) };
        Self { op, slot }
    }

    /// `None` if `roots` belongs to another operation, so someone kept this
    /// until after its function ended.
    unsafe fn get(&self, roots: Roots) -> Option<RawVal> {
        unsafe {
            let is_same = !roots.op.is_null() && ffi::baml_native_rt_async_id(roots.op) == self.op;
            is_same.then(|| roots.get(self.slot))
        }
    }
}

/// A BAML panic, such as [`DivisionByZero`] or one that a BAML function raised.
pub struct Panic(Repr);

enum Repr {
    New {
        /// Index in the runtime's table of well-known classes.
        class: usize,
        fields: Vec<Json>,
    },
    Caught(Caught),
}

impl fmt::Debug for Panic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Repr::New { class, fields } => f.debug_tuple(NAMES[*class]).field(fields).finish(),
            Repr::Caught(_) => f.write_str("a panic of a BAML function"),
        }
    }
}

impl Panic {
    /// # Safety
    /// Entry `slot` of `roots`, which belongs to an async operation, must hold
    /// a panic and stay until the operation ends.
    pub(super) unsafe fn caught(roots: Roots, slot: u32) -> Self {
        Self(Repr::Caught(unsafe { Caught::new(roots, slot) }))
    }

    /// # Safety
    /// As for [`IntoBaml::encode`].
    pub(super) unsafe fn encode(self, roots: Roots) -> RawVal {
        let (class, fields) = match self.0 {
            Repr::New { class, fields } => (class, fields),
            Repr::Caught(caught) => unsafe {
                if let Some(raw) = caught.get(roots) {
                    return raw;
                }
                let message = "a BAML function that was called earlier panicked".into();
                return Self::from(UserPanic { message }).encode(roots);
            },
        };
        let ctx = roots.ctx;
        let mut raw = RawVal::NULL;
        unsafe {
            let _guard = __glue::RootMarkGuard::enter(ctx);
            let slots: Vec<usize> = fields
                .into_iter()
                .map(|field| __glue::push_root_raw(ctx, field.encode(roots, Expected::UNKNOWN)))
                .collect();
            let fields: Vec<RawVal> = slots
                .into_iter()
                .map(|slot| __glue::get_root_raw(ctx, slot))
                .collect();
            ffi::baml_native_rt_alloc_panic(
                ctx,
                class,
                fields.as_ptr(),
                fields.len(),
                &raw mut raw,
            );
        }
        raw
    }
}

/// An `int | bigint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Integer {
    Int(i64),
    BigInt(BigInt),
}

impl From<i64> for Integer {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<BigInt> for Integer {
    fn from(value: BigInt) -> Self {
        Self::BigInt(value)
    }
}

impl From<Integer> for Json {
    fn from(value: Integer) -> Self {
        match value {
            Integer::Int(value) => Self::Int(value),
            Integer::BigInt(value) => Self::BigInt(value),
        }
    }
}

impl From<i64> for Json {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<BamlStr> for Json {
    fn from(value: BamlStr) -> Self {
        Self::String(value)
    }
}

impl From<Option<BamlStr>> for Json {
    fn from(value: Option<BamlStr>) -> Self {
        value.map_or(Self::Null, Self::String)
    }
}

/// The classes of `baml.panics`, in the order of the runtime's table.
macro_rules! panics {
    ($dollar:tt $($name:ident { $($field:ident: $ty:ty),* })*) => {
        $(
            #[doc = concat!("The panic `baml.panics.", stringify!($name), "`.")]
            #[derive(Debug, Clone, PartialEq, Eq)]
            pub struct $name {
                $(pub $field: $ty,)*
            }

            impl From<$name> for Panic {
                fn from(panic: $name) -> Self {
                    Self(Repr::New {
                        class: Class::$name as usize,
                        fields: vec![$(panic.$field.into()),*],
                    })
                }
            }
        )*

        enum Class {
            $($name,)*
        }

        /// Lets `?` and `.into()` turn each panic into the package's `Throws`.
        #[doc(hidden)]
        #[macro_export]
        macro_rules! __baml_throws_panics {
            ($dollar throws:ident) => {$(
                impl<E> ::core::convert::From<$crate::api::$name> for $dollar throws<E> {
                    fn from(panic: $crate::api::$name) -> Self {
                        Self::Panic(panic.into())
                    }
                }
            )*};
        }

        const NAMES: &[&str] = &[$(stringify!($name)),*];

        #[cfg(test)]
        const FIELDS: &[&[&str]] = &[$(&[$(stringify!($field)),*]),*];
    };
}

panics! { $
    DivisionByZero { dividend: Integer }
    IndexOutOfBounds { index: i64, length: i64 }
    InvalidFieldAccess { field_index: i64, field_count: i64 }
    MapKeyNotFound { key: BamlStr }
    StackOverflow { message: BamlStr }
    AssertionFailed { message: BamlStr }
    Unreachable { message: BamlStr }
    Cancelled { message: BamlStr }
    UserPanic { message: BamlStr }
    Exit { code: i64 }
    AllocFailure { message: BamlStr }
    HostUnavailable { resource: BamlStr, message: BamlStr }
    NegativeBitShift { message: BamlStr }
    SdkPanic { message: BamlStr }
    HostContractViolation {
        message: BamlStr,
        class_name: Option<BamlStr>,
        language: Option<BamlStr>
    }
    Todo { message: BamlStr }
}

#[cfg(test)]
mod tests {
    use bex2_abi::WellKnownClass;

    use super::{FIELDS, NAMES};

    /// BAML cannot see which class an index stands for before it is wrong.
    #[test]
    fn panic_classes_match_the_runtime_table() {
        let ours = NAMES.iter().copied().zip(FIELDS.iter().copied());
        let runtime = WellKnownClass::ALL
            .into_iter()
            .filter(|class| class.is_panic())
            .map(|class| (class.baml_path().1, class.field_names()));
        assert!(ours.eq(runtime));
    }
}
