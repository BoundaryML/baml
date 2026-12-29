//! Macros for the generated types of the standard library crates
//! (`std_common_bindings`, and the error enums of each `std_*` crate).
//!
//! The generated code has the structs, enums and signatures that people read.
//! The macros add the `unsafe` impls, which are the same for every type.
//! `$symbol` is the static that holds the runtime's object.

/// What every class needs, next to its marker type `Instance`.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_class {
    ($symbol:ident) => {
        unsafe impl $crate::__glue::__BamlMarkerType for Instance {
            #[inline]
            unsafe fn marker_baml_type(ctx: *mut $crate::BamlCtx) -> $crate::__glue::RawVal {
                unsafe { $crate::__glue::type_class(ctx, $crate::__baml_symbol!($symbol)) }
            }
        }

        #[inline]
        pub fn downcast<'a, R: ::core::convert::Into<$crate::Ref<'a, $crate::Any>>>(
            val: R,
        ) -> ::core::option::Option<$crate::Ref<'a, Instance>> {
            unsafe {
                $crate::__glue::downcast_instance::<Instance>(
                    val.into(),
                    $crate::__baml_symbol!($symbol),
                )
            }
        }
    };
}

/// Makes a BAML object from its fields, in order. Each field is a root until
/// all are done, because making the next one can move it.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_new_object {
    ($ctx:expr, $symbol:ident, []) => {
        unsafe {
            $crate::__glue::alloc_instance_by_class($ctx, $crate::__baml_symbol!($symbol), &[])
        }
    };
    ($ctx:expr, $symbol:ident, [$($field:expr),+ $(,)?]) => {{
        let ctx = $ctx;
        let _root_guard = unsafe { $crate::__glue::RootMarkGuard::enter(ctx) };
        let slots = [$({
            let field = unsafe { $crate::__glue::__ToRawVal::to_raw($field, ctx) };
            unsafe { $crate::__glue::push_root_raw(ctx, field) }
        }),+];
        let fields = slots.map(|slot| unsafe { $crate::__glue::get_root_raw(ctx, slot) });
        unsafe {
            $crate::__glue::alloc_instance_by_class(ctx, $crate::__baml_symbol!($symbol), &fields)
        }
    }};
}

/// The body of a class's `alloc`: a new object, as a root of `$gc`.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_alloc {
    ($gc:expr, $symbol:ident, $fields:tt) => {{
        let gc = $gc.as_mut();
        let ctx = unsafe { $crate::__glue::gc_ctx_ptr(gc) };
        let object = $crate::__std_new_object!(ctx, $symbol, $fields);
        unsafe { $crate::__glue::push_typed_root_unchecked(gc, object) }
    }};
}

/// `instance` (shared handle), `instance_cloneable` (`baml.deep_copy`-forking
/// handle) and `instance_eq`, which make a BAML object of a `rust class`.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_rust_class {
    ($symbol:ident) => {
        $crate::__std_rust_class!($symbol, instance, alloc_rust_instance_by_class);
        $crate::__std_rust_class!(
            $symbol,
            instance_cloneable,
            alloc_cloneable_rust_instance_by_class,
            ::core::clone::Clone
        );
        $crate::__std_rust_class!(
            $symbol,
            instance_eq,
            alloc_eq_rust_instance_by_class,
            ::core::cmp::PartialEq + ::core::hash::Hash
        );
    };
    ($symbol:ident, $name:ident, $alloc:ident $(, $($bound:tt)+)?) => {
        #[inline]
        pub fn $name<
            's,
            G: ::core::convert::AsMut<$crate::Gc<'s>>,
            T: $crate::RustClassBacking<Marker = Instance> $(+ $($bound)+)?,
        >(
            gc: &mut G,
            value: T,
        ) -> $crate::Root<'s, Instance> {
            unsafe {
                $crate::__glue::$alloc(gc.as_mut(), $crate::__baml_symbol!($symbol), value)
            }
        }
    };
}

/// What the `Owned` struct of a class needs besides its conversions.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_value {
    ($name:ident, $marker:ty) => {
        impl $crate::__glue::__BamlOwned for $name {
            type Marker = $marker;
        }
        impl $crate::__glue::__BamlFromOwned for $name {
            type Marker = $marker;
        }

        unsafe impl<C: $crate::__glue::__BamlCtxMarker> $crate::__glue::__IntoThrownRawVal<C>
            for $name
        {
            #[inline]
            unsafe fn into_thrown_raw(self, ctx: *mut C) -> ($crate::__glue::RawVal, bool) {
                let ctx = <C as $crate::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                (
                    unsafe { $crate::__glue::__ToRawVal::to_raw(self, ctx) },
                    false,
                )
            }
        }
    };
}

/// The `Owned` struct of a class whose fields all convert by themselves.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_owned {
    ($symbol:ident, [$($field:ident),* $(,)?]) => {
        $crate::__std_value!(Owned, Instance);

        unsafe impl $crate::__glue::__FromRawVal for Owned {
            unsafe fn from_raw(ctx: *mut $crate::BamlCtx, raw: $crate::__glue::RawVal) -> Self {
                let _ = (ctx, raw);
                let mut _next = 0;
                Self {
                    $($field: {
                        let field = unsafe { $crate::__glue::instance_get_field(raw, _next) };
                        _next += 1;
                        unsafe { $crate::__glue::__FromRawVal::from_raw(ctx, field) }
                    },)*
                }
            }
        }

        unsafe impl<C: $crate::__glue::__BamlCtxMarker> $crate::__glue::__ToRawVal<C> for Owned {
            #[inline]
            unsafe fn to_raw(self, ctx: *mut C) -> $crate::__glue::RawVal {
                let ctx = <C as $crate::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                $crate::__std_new_object!(ctx, $symbol, [$(self.$field),*])
            }

            #[inline]
            unsafe fn baml_type(ctx: *mut $crate::BamlCtx) -> $crate::__glue::RawVal {
                unsafe { $crate::__glue::type_class(ctx, $crate::__baml_symbol!($symbol)) }
            }
        }
    };
}

/// What enums need to also be used as they are in async functions.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_async_value {
    ($name:ident) => {
        unsafe impl $crate::__glue::__AsyncToRawVal for $name {
            #[inline]
            unsafe fn async_to_raw(
                self,
                ctx: *mut $crate::BamlCtx,
                _op_ptr: *mut ::core::ffi::c_void,
            ) -> $crate::__glue::RawVal {
                unsafe { $crate::__glue::__ToRawVal::to_raw(self, ctx) }
            }
        }

        unsafe impl $crate::__glue::__AsyncIntoThrownRawVal for $name {
            #[inline]
            unsafe fn async_into_thrown_raw(
                self,
                ctx: *mut $crate::BamlCtx,
                _op_ptr: *mut ::core::ffi::c_void,
            ) -> ($crate::__glue::RawVal, bool) {
                (
                    unsafe { $crate::__glue::__ToRawVal::to_raw(self, ctx) },
                    false,
                )
            }
        }
    };
}

/// A BAML enum. The Rust enum has the same variants in the same order, and
/// `$display` is its name in BAML.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_enum {
    ($name:ident, $display:literal, $symbol:ident, [$($variant:ident),* $(,)?]) => {
        $crate::__std_value!($name, Self);
        $crate::__std_async_value!($name);

        unsafe impl $crate::__glue::__FromRawVal for $name {
            unsafe fn from_raw(_ctx: *mut $crate::BamlCtx, raw: $crate::__glue::RawVal) -> Self {
                const ALL: &[$name] = &[$($name::$variant),*];
                let index = unsafe { $crate::__glue::enum_discriminant(raw) };
                usize::try_from(index)
                    .ok()
                    .and_then(|index| ALL.get(index).copied())
                    .unwrap_or_else(|| {
                        panic!("invalid enum discriminant {index} for {}", $display)
                    })
            }
        }

        unsafe impl<C: $crate::__glue::__BamlCtxMarker> $crate::__glue::__ToRawVal<C> for $name {
            #[inline]
            unsafe fn to_raw(self, _ctx: *mut C) -> $crate::__glue::RawVal {
                let object = $crate::__baml_symbol!($symbol);
                unsafe { $crate::__glue::alloc_enum_by_ptr(object, self as i64) }
            }

            #[inline]
            unsafe fn baml_type(ctx: *mut $crate::BamlCtx) -> $crate::__glue::RawVal {
                unsafe { $crate::__glue::type_enum(ctx, $crate::__baml_symbol!($symbol)) }
            }
        }

        unsafe impl $crate::__glue::__BamlMarkerType for $name {
            #[inline]
            unsafe fn marker_baml_type(ctx: *mut $crate::BamlCtx) -> $crate::__glue::RawVal {
                unsafe { $crate::__glue::type_enum(ctx, $crate::__baml_symbol!($symbol)) }
            }
        }
    };
}

/// An enum for a union of string literals.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_literals {
    ($name:ident, $display:literal, [$($variant:ident = $literal:literal),* $(,)?]) => {
        $crate::__std_value!($name, Self);
        $crate::__std_async_value!($name);

        impl $name {
            #[inline]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $literal,)*
                }
            }
        }

        unsafe impl $crate::__glue::__FromRawVal for $name {
            unsafe fn from_raw(_ctx: *mut $crate::BamlCtx, raw: $crate::__glue::RawVal) -> Self {
                match unsafe { $crate::__glue::borrow_str(raw) } {
                    $($literal => Self::$variant,)*
                    other => panic!("invalid literal value {other:?} for {}", $display),
                }
            }
        }

        unsafe impl<C: $crate::__glue::__BamlCtxMarker> $crate::__glue::__ToRawVal<C> for $name {
            #[inline]
            unsafe fn to_raw(self, ctx: *mut C) -> $crate::__glue::RawVal {
                let ctx = <C as $crate::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                unsafe { <&str as $crate::__glue::__ToRawVal>::to_raw(self.as_str(), ctx) }
            }
        }

        unsafe impl $crate::__glue::__BamlMarkerType for $name {
            #[inline]
            unsafe fn marker_baml_type(_ctx: *mut $crate::BamlCtx) -> $crate::__glue::RawVal {
                $crate::__glue::RawVal::NULL
            }
        }
    };
}

/// The impl that throws the value that an enum holds. `$is_panic` is whether
/// its variants are panics. An enum of errors also has a last variant for them,
/// which knows how to throw itself.
///
/// `C` is only ever [`BamlCtx`](crate::BamlCtx). It keeps the impl generic, so
/// that a crate which does not use it does not link the symbols of its classes.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_throws {
    // Only a task that works with BAML objects also needs the operation.
    (async $enum:ty, $is_panic:literal, [$($variant:ident),* $(,)?] $(, $panic:ident)?) => {
        unsafe impl $crate::__glue::__AsyncIntoThrownRawVal for $enum {
            unsafe fn async_into_thrown_raw(
                self,
                ctx: *mut $crate::BamlCtx,
                op_ptr: *mut ::core::ffi::c_void,
            ) -> ($crate::__glue::RawVal, bool) {
                match self {
                    $(Self::$variant(value) => (
                        unsafe { $crate::__glue::__AsyncToRawVal::async_to_raw(value, ctx, op_ptr) },
                        $is_panic,
                    ),)*
                    $(Self::$panic(panic) => unsafe {
                        $crate::__glue::__AsyncIntoThrownRawVal::async_into_thrown_raw(
                            panic, ctx, op_ptr,
                        )
                    },)?
                }
            }
        }
    };
    ($enum:ty, $is_panic:literal, [$($variant:ident),* $(,)?] $(, $panic:ident)?) => {
        unsafe impl<C: $crate::__glue::__BamlCtxMarker> $crate::__glue::__IntoThrownRawVal<C>
            for $enum
        {
            unsafe fn into_thrown_raw(self, ctx: *mut C) -> ($crate::__glue::RawVal, bool) {
                let ctx = <C as $crate::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                match self {
                    $(Self::$variant(value) => (
                        unsafe { $crate::__glue::__ToRawVal::to_raw(value, ctx) },
                        $is_panic,
                    ),)*
                    $(Self::$panic(panic) => unsafe {
                        $crate::__glue::__IntoThrownRawVal::into_thrown_raw(panic, ctx)
                    },)?
                }
            }
        }
    };
}

/// The enum with the errors of a function that throws several classes: `From`
/// for what each variant holds, so that `?` works, and [`__std_throws!`].
#[doc(hidden)]
#[macro_export]
macro_rules! __std_errors {
    (async $enum:ident<$life:lifetime>, $errors:tt) => {
        $crate::__std_errors!(@from [<$life>] $enum<$life>, $errors);
        $crate::__std_errors!(@throws [async] $enum<'_>, $errors);
    };
    ($enum:ident<$life:lifetime>, $errors:tt) => {
        $crate::__std_errors!(@from [<$life>] $enum<$life>, $errors);
        $crate::__std_errors!(@throws [] $enum<'_>, $errors);
    };
    ($enum:ident, $errors:tt) => {
        $crate::__std_errors!(@from [] $enum, $errors);
        $crate::__std_errors!(@throws [] $enum, $errors);
    };
    (@from $generics:tt $enum:ty, [$($variant:ident as $error:ty),* $(,)?]) => {
        $($crate::__std_errors!(@from_one $generics $enum, $variant, $error);)*
    };
    (@from_one [$($generics:tt)*] $enum:ty, $variant:ident, $error:ty) => {
        impl $($generics)* ::core::convert::From<$error> for $enum {
            fn from(error: $error) -> Self {
                Self::$variant(error)
            }
        }
    };
    (@throws [$($mode:tt)?] $enum:ty, [Panic as $panic:ty $(, $variant:ident as $error:ty)* $(,)?]) => {
        $crate::__std_throws!($($mode)? $enum, false, [$($variant),*], Panic);
    };
}

/// `OwnedThrow`, `GcThrow` and `AsyncGcThrow`: an error of one type, or a panic.
/// `?` works on both.
#[doc(hidden)]
#[macro_export]
macro_rules! __std_throw_enum {
    ([$($life:lifetime)?] $enum:ident, $panic:ty, $throw:ident::$into_thrown:ident $(, $op_ptr:ident)?) => {
        impl<$($life,)? E> ::core::convert::From<$panic> for $enum<$($life,)? E> {
            fn from(panic: $panic) -> Self {
                Self::Panic(panic)
            }
        }

        impl<$($life,)? E: $crate::__glue::__BamlError> ::core::convert::From<E>
            for $enum<$($life,)? E>
        {
            fn from(error: E) -> Self {
                Self::Error(error)
            }
        }

        unsafe impl<$($life,)? E: $crate::__glue::$throw> $crate::__glue::$throw
            for $enum<$($life,)? E>
        {
            unsafe fn $into_thrown(
                self,
                ctx: *mut $crate::BamlCtx,
                $($op_ptr: *mut ::core::ffi::c_void,)?
            ) -> ($crate::__glue::RawVal, bool) {
                match self {
                    Self::Error(error) => unsafe { error.$into_thrown(ctx $(, $op_ptr)?) },
                    Self::Panic(panic) => unsafe { panic.$into_thrown(ctx $(, $op_ptr)?) },
                }
            }
        }
    };
}
