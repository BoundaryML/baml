//! Macros for the types of the generated crate.
//!
//! The generated code has the structs, enums and field accessors that people
//! read. The macros add the `unsafe` impls, which are the same for every type.
//!
//! Types in an invocation are full paths, because a type parameter may be named
//! like a type. `$symbol` is the static that holds the runtime's object.

/// A BAML class: what `Ref`, `Handle` and `cast` need to know about it.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_class {
    ($name:ident { read: $fields:ident, write: $fields_mut:ident, exact: $exact:literal, symbol: $symbol:ident }) => {
        unsafe impl $crate::api::BamlType for $name {
            type Ref<'a> = $crate::api::Ref<'a, Self>;
            type Held<'s> = $crate::api::Handle<'s, Self>;
            type Arg<'h> = &'h $crate::api::Handle<'h, Self>;

            const EXACT: bool = $exact;

            unsafe fn type_object(ctx: *mut $crate::BamlCtx) -> $crate::api::glue::RawVal {
                if !$exact {
                    return $crate::api::glue::RawVal::NULL;
                }
                let class = <Self as $crate::api::glue::Class>::class();
                unsafe { $crate::api::glue::type_class(ctx, class) }
            }
        }

        unsafe impl $crate::api::glue::Class for $name {
            type Fields<'a> = $fields<'a>;
            type FieldsMut<'b, 's: 'b> = $fields_mut<'b, 's>;

            fn class() -> *const u8 {
                $crate::api::glue::symbol!($symbol)
            }
        }

        unsafe impl $crate::api::glue::Cast for $name {
            unsafe fn matches(raw: $crate::api::glue::RawVal) -> bool {
                let class = <Self as $crate::api::glue::Class>::class();
                unsafe { $crate::api::glue::is_instance_of_class(raw, class) }
            }
        }
    };
}

/// A class whose Rust struct can hold everything that the BAML object holds.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_owned_class {
    ($name:ident { $($index:literal $field:ident: $ty:ty,)* }) => {
        unsafe impl $crate::api::glue::IntoBaml<$name> for $name {
            unsafe fn encode(
                self,
                roots: $crate::api::glue::Roots,
                _expected: $crate::api::glue::Expected,
            ) -> $crate::api::glue::RawVal {
                const FIELDS: &[usize] = &[$($index),*];
                let class = <Self as $crate::api::glue::Class>::class();
                unsafe {
                    $crate::api::glue::Fields::<{ FIELDS.len() }>::new(roots, class)
                        $(.field::<$ty>(self.$field))*
                        .finish()
                }
            }
        }

        unsafe impl $crate::api::glue::ReadOwned<$name> for $name {
            #[allow(unused_variables, reason = "a class can have no fields")]
            unsafe fn read(
                raw: $crate::api::glue::RawVal,
                depth: $crate::api::glue::Depth,
            ) -> Self {
                let depth = depth.down();
                Self {
                    $($field: unsafe {
                        $crate::api::glue::ReadOwned::<$ty>::read(
                            $crate::api::glue::instance_get_field(raw, $index),
                            depth,
                        )
                    },)*
                }
            }
        }
    };
}

/// A class whose only field is `message: string`, which makes it short to wrap
/// the error of a library.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_message_class {
    ($name:ident) => {
        impl $name {
            #[must_use]
            pub fn new(message: impl ::core::convert::Into<$crate::api::BamlStr>) -> Self {
                Self {
                    message: message.into(),
                }
            }

            /// Uses the text that `error` displays, as in
            /// `.map_err(ParseError::from_display)`.
            #[must_use]
            pub fn from_display(error: impl ::core::fmt::Display) -> Self {
                Self::new(::std::string::ToString::to_string(&error))
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.pad(&self.message)
            }
        }

        impl ::core::error::Error for $name {}
    };
}

/// A BAML enum. The Rust enum has the same variants in the same order.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_enum {
    ($name:ident { $($variant:ident,)* } symbol: $symbol:ident) => {
        unsafe impl $crate::api::BamlType for $name {
            type Ref<'a> = Self;
            type Held<'s> = Self;
            type Arg<'h> = Self;

            const EXACT: bool = true;

            unsafe fn type_object(ctx: *mut $crate::BamlCtx) -> $crate::api::glue::RawVal {
                unsafe { $crate::api::glue::type_enum(ctx, $crate::api::glue::symbol!($symbol)) }
            }
        }

        unsafe impl $crate::api::glue::Cast for $name {
            unsafe fn matches(raw: $crate::api::glue::RawVal) -> bool {
                unsafe { $crate::api::glue::is_enum_of(raw, $crate::api::glue::symbol!($symbol)) }
            }
        }

        unsafe impl<C: ::core::marker::Copy> $crate::api::glue::Decode<C> for $name {
            unsafe fn decode(_cx: C, raw: $crate::api::glue::RawVal) -> Self {
                const ALL: &[$name] = &[$($name::$variant),*];
                let index = unsafe { $crate::api::glue::enum_discriminant(raw) };
                ALL[usize::try_from(index).expect("a variant has an index")]
            }
        }

        unsafe impl $crate::api::glue::IntoBaml<$name> for $name {
            unsafe fn encode(
                self,
                _roots: $crate::api::glue::Roots,
                _expected: $crate::api::glue::Expected,
            ) -> $crate::api::glue::RawVal {
                let object = $crate::api::glue::symbol!($symbol);
                unsafe { $crate::api::glue::alloc_enum_by_ptr(object, self as i64) }
            }
        }

        unsafe impl $crate::api::glue::ReadOwned<$name> for $name {
            unsafe fn read(
                raw: $crate::api::glue::RawVal,
                _depth: $crate::api::glue::Depth,
            ) -> Self {
                unsafe { $crate::api::glue::Decode::decode((), raw) }
            }
        }
    };
}

/// A union. `objects` are the variants that look different as a `Ref`, as a
/// `Handle` and as an owned value. The Rust enum has a type parameter for each,
/// and its defaults make the type that stands for the BAML union.
///
/// No two variants match the same value, so their order does not matter.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_union {
    ($name:ident {
        objects { $($object:ident: $object_ty:ty, $object_matches:expr;)* }
        values { $($value:ident($rust:ty): $value_ty:ty, $value_matches:expr;)* }
        literals { $($literal:ident = $text:expr;)* }
        owned: $owned:tt
    }) => {
        unsafe impl $crate::api::BamlType for $name {
            type Ref<'a> = $name<$(<$object_ty as $crate::api::BamlType>::Ref<'a>),*>;
            type Held<'s> = $name<$(<$object_ty as $crate::api::BamlType>::Held<'s>),*>;
            type Arg<'h> = $name<$(<$object_ty as $crate::api::BamlType>::Arg<'h>),*>;

            const EXACT: bool = true
                $(&& <$object_ty as $crate::api::BamlType>::EXACT)*
                $(&& <$value_ty as $crate::api::BamlType>::EXACT)*;

            unsafe fn type_object(ctx: *mut $crate::BamlCtx) -> $crate::api::glue::RawVal {
                unsafe {
                    $crate::api::glue::type_union(ctx, &[
                        $(<$object_ty as $crate::api::BamlType>::type_object,)*
                        $(<$value_ty as $crate::api::BamlType>::type_object,)*
                        $(|ctx| $crate::api::glue::Literal::type_object($text, ctx),)*
                    ])
                }
            }
        }

        impl $name {
            /// Which values of the union's own type there are. A list is only
            /// known to be one, and not what is in it.
            #[doc(hidden)]
            pub unsafe fn is_variant(raw: $crate::api::glue::RawVal) -> bool {
                unsafe {
                    false
                        $(|| ($object_matches)(raw))*
                        $(|| ($value_matches)(raw))*
                        $(|| $crate::api::glue::Literal::matches($text, raw))*
                }
            }
        }

        unsafe impl<C: ::core::marker::Copy, $($object: $crate::api::glue::Decode<C>),*>
            $crate::api::glue::Decode<C> for $name<$($object),*>
        {
            #[allow(unused_variables, reason = "a union can have only literals")]
            unsafe fn decode(cx: C, raw: $crate::api::glue::RawVal) -> Self {
                unsafe {
                    $(if ($object_matches)(raw) {
                        return Self::$object($crate::api::glue::Decode::decode(cx, raw));
                    })*
                    $(if ($value_matches)(raw) {
                        return Self::$value($crate::api::glue::Decode::decode(cx, raw));
                    })*
                    $(if $crate::api::glue::Literal::matches($text, raw) {
                        return Self::$literal;
                    })*
                }
                $crate::api::glue::no_variant(stringify!($name))
            }
        }

        unsafe impl<$($object: $crate::api::glue::IntoBaml<$object_ty>),*>
            $crate::api::glue::IntoBaml<$name> for $name<$($object),*>
        {
            #[allow(unused_variables, reason = "a union can have no objects")]
            unsafe fn pin(&mut self, roots: $crate::api::glue::Roots) {
                match self {
                    $(Self::$object(value) => unsafe { value.pin(roots) },)*
                    #[allow(unreachable_patterns, reason = "it can have only objects")]
                    _ => {}
                }
            }

            #[allow(unused_variables, reason = "a union can have only literals")]
            unsafe fn encode(
                self,
                roots: $crate::api::glue::Roots,
                expected: $crate::api::glue::Expected,
            ) -> $crate::api::glue::RawVal {
                unsafe {
                    match self {
                        $(Self::$object(value) => value.encode(roots, expected),)*
                        $(Self::$value(value) => {
                            $crate::api::glue::IntoBaml::<$value_ty>::encode(value, roots, expected)
                        })*
                        $(Self::$literal => {
                            $crate::api::glue::Literal::encode($text, roots)
                        })*
                    }
                }
            }
        }

        $crate::__baml_owned_union!($owned $name {
            $($object: $object_ty, $object_matches;)*
            $($value: $value_ty, $value_matches;)*
        } { $($literal = $text;)* });
    };
}

/// For a union whose variants can all be told from any other value.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_union_cast {
    ($name:ident) => {
        unsafe impl $crate::api::glue::Cast for $name {
            unsafe fn matches(raw: $crate::api::glue::RawVal) -> bool {
                unsafe { Self::is_variant(raw) }
            }
        }
    };
}

/// The impl that copies a whole union out of BAML, if Rust can hold it.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_owned_union {
    (false $($rest:tt)*) => {};
    (true $name:ident {
        $($value:ident: $value_ty:ty, $value_matches:expr;)*
    } { $($literal:ident = $text:expr;)* }) => {
        unsafe impl $crate::api::glue::ReadOwned<$name> for $name {
            #[allow(unused_variables, reason = "a union can have only literals")]
            unsafe fn read(
                raw: $crate::api::glue::RawVal,
                depth: $crate::api::glue::Depth,
            ) -> Self {
                unsafe {
                    $(if ($value_matches)(raw) {
                        return Self::$value(
                            $crate::api::glue::ReadOwned::<$value_ty>::read(raw, depth),
                        );
                    })*
                    $(if $crate::api::glue::Literal::matches($text, raw) {
                        return Self::$literal;
                    })*
                }
                $crate::api::glue::no_variant(stringify!($name))
            }
        }
    };
}

/// What the package's `Throws` can be made from, whatever error it is for.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_throws {
    ($throws:ident) => {
        impl<E> ::core::convert::From<$crate::api::CallError<E>> for $throws<E> {
            fn from(error: $crate::api::CallError<E>) -> Self {
                match error {
                    $crate::api::CallError::Error(error) => Self::Error(error),
                    $crate::api::CallError::Panic(panic) => Self::Panic(panic),
                }
            }
        }

        impl<E> ::core::convert::From<$throws<E>> for $crate::api::CallError<E> {
            fn from(error: $throws<E>) -> Self {
                match error {
                    $throws::Error(error) => Self::Error(error),
                    $throws::Panic(panic) => Self::Panic(panic),
                }
            }
        }

        impl<E> ::core::convert::From<$crate::api::Panic> for $throws<E> {
            fn from(panic: $crate::api::Panic) -> Self {
                Self::Panic(panic)
            }
        }

        $crate::__baml_throws_panics!($throws);
    };
}

/// Lets `?` turn the error `$from` into the error `$to` of the package's
/// `Throws`, also when it comes from a call. `$convert` does it for the error.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_throws_error {
    ($throws:ident: $($from:ty => $to:ty, $convert:expr;)*) => {$(
        impl ::core::convert::From<$throws<$from>> for $throws<$to> {
            fn from(error: $throws<$from>) -> Self {
                let convert: fn($from) -> $to = $convert;
                match error {
                    $throws::Error(error) => Self::Error(convert(error)),
                    $throws::Panic(panic) => Self::Panic(panic),
                }
            }
        }

        impl ::core::convert::From<$crate::api::CallError<$from>> for $throws<$to> {
            fn from(error: $crate::api::CallError<$from>) -> Self {
                $throws::<$from>::from(error).into()
            }
        }
    )*};
}

/// The address that the static `$symbol` holds, which the program fills in when
/// it starts.
#[doc(hidden)]
#[macro_export]
macro_rules! __baml_symbol {
    ($symbol:ident) => {{
        unsafe extern "C" {
            static $symbol: *const u8;
        }
        // SAFETY: Compiled BAML defines the static, and fills it in before any
        // Rust function runs.
        unsafe { $symbol }
    }};
}
