//! `baml_native`: the runtime of generated Rust SDKs on the native back end
//! (`backend = "native"` in a `[bridge.x]` section of `baml.toml`).
//!
//! The generated SDK calls a BAML program compiled with
//! `baml build --shared`. Values cross as bytes in the library's
//! format: the generated code encodes arguments and decodes results with
//! straight-line code per type, against the [`Writer`] and [`Reader`] here.
//! This crate loads the library, binds its C functions, runs calls, and maps
//! call statuses to [`Error`].
//!
//! A generated SDK names this crate `baml_bridge` in its manifest
//! (`baml_bridge = { package = "baml_native", ... }`), so the paths code
//! uses through the SDK (`baml_sdk::baml_bridge::Error`, `OptionalArg`,
//! `Map`, ...) stay the same when it switches back ends.
//!
//! Async functions work with any executor: there is no dependency on tokio
//! or another runtime. See [`Library`] for how a future is woken and what
//! dropping one does.

mod check;
mod dynamic;
pub mod error;
mod function;
pub mod handles;
pub mod host;
mod json;
mod library;
pub mod sysops;
#[cfg(test)]
mod tests;
mod typed;
mod value;
mod wire;

pub use error::{
    ArgumentError, DecodeError, EncodeError, Error, HandleError, SdkError, ThrownValue,
};
pub use function::{BamlFunction, CallOptions, CancelHandle, FunctionArgs, Handle};
pub use handles::{
    BamlTypeDesc, BigIntArg, BigIntRef, BytesArg, BytesRef, DecodeMapKey, DecodeRef, EncodeMixed,
    FnRef, FromObjectHandle, FutureAwait, FutureRef, IntoListArg, IntoMapArg, ListRef, MapKeyInput,
    MapRef, MaybeArg, ObjectHandle, RefObject, ScalarArg, SnapshotType, StringArg, StringRef,
    TupleRef, WeakHandle, WeakRef, handle_kind,
};
pub use host::{HostCallable, HostCallback, HostValue, markers};
// reexports
pub use indexmap::IndexMap;
#[doc(hidden)]
pub use json::{decode_json, encode_json};
pub use library::{AbiInfo, FunctionDecl, Library, LibrarySlot, Linked, Program, TypeDecl};
pub use num_bigint::BigInt;
pub use serde_json;
pub use sysops::{
    EnvHandler, EnvMode, EnvProvider, HttpClient, HttpError, HttpHandler, HttpMode, HttpRequest,
    HttpResponse, InitConfig, OutputMode, RawSysopHandler, SysopCompleter, SysopKind, SysopPolicy,
};
#[doc(hidden)]
pub use typed::{
    UnionLayout, generic_union_refusal, literal_type, named_type, union_member_index,
    union_member_number, union_type,
};
pub use value::{Value, decode_dynamic, encode_dynamic};
pub use wire::{Reader, Writer, arg_mode, tag, value_mode};

/// The bound of a type parameter of a generic function or class
/// (`baml_bridge::BamlValue`, as today): a Rust type that has a BAML type
/// (given to the library to instantiate the function) and both of its
/// forms. Every BAML-shaped Rust type has it: primitives, `Option`, `Vec`,
/// `Map<String, _>`, tuples, `Value`, `Json`, `HostValue`, and every
/// generated class, enum and union.
pub trait BamlValue:
    codec::BamlType
    + codec::Encode
    + codec::Decode
    + codec::EncodeDynamic
    + codec::FromDynamic
    + Send
    + 'static
{
}

impl<T> BamlValue for T where
    T: codec::BamlType
        + codec::Encode
        + codec::Decode
        + codec::EncodeDynamic
        + codec::FromDynamic
        + Send
        + 'static
{
}

/// The bound of a callback's error type (the effect of a callback whose
/// function type declares no `throws`), which the call reads back from a
/// thrown value.
#[doc(hidden)]
pub trait BamlThrows: codec::FromDynamic + Send + 'static {}

impl<T: codec::FromDynamic + Send + 'static> BamlThrows for T {}

/// One type argument of a generic call: its Rust type's identity (the
/// instantiation cache's key) and its BAML type.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct TypeArg {
    pub(crate) id: std::any::TypeId,
    pub(crate) json: fn() -> Json,
}

impl TypeArg {
    #[inline]
    pub fn of<T: codec::BamlType + 'static>() -> Self {
        Self {
            id: std::any::TypeId::of::<T>(),
            json: T::baml_type,
        }
    }
}

/// What this process holds for the library, for tests and leak checks:
/// handles, host-value tokens (and values let go but kept for a result
/// still being read), and host functions.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    pub handles: i64,
    pub host_values: usize,
    pub host_values_kept: usize,
    pub host_fns: usize,
}

#[doc(hidden)]
pub fn held() -> Held {
    let (host_values, host_values_kept) = host::host_value_counts();
    Held {
        handles: function::live_handle_count(),
        host_values,
        host_values_kept,
        host_fns: host::host_fn_count(),
    }
}

/// The canonical BAML language version this crate was released as (the
/// same value `baml_bridge::get_version` returns).
pub fn get_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The same as [`get_version`], under `baml_bridge`'s second name.
pub fn get_toolchain_version() -> &'static str {
    get_version()
}

/// Order-preserving map type of BAML `map` values.
pub type Map<K, V> = indexmap::IndexMap<K, V>;

/// A JSON value (`baml.json.json`).
pub type Json = serde_json::Value;

/// An argument for a BAML parameter that has a default.
///
/// Generated functions accept `impl Into<OptionalArg<T>>`, so call sites
/// pass a plain value, `None` for explicit null, or `Unset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionalArg<T> {
    /// Omit the argument; the library applies the BAML default.
    Unset,
    /// Pass the wrapped value.
    Set(T),
}

impl<T> From<T> for OptionalArg<T> {
    fn from(value: T) -> Self {
        OptionalArg::Set(value)
    }
}

/// Codecs of generated types. Generated code implements these for every
/// class, enum and union it emits; nothing outside generated code needs them.
#[doc(hidden)]
pub mod codec {
    use super::{DecodeError, Reader, Writer};

    /// A Rust type's BAML type, written as `baml_lib_describe` writes types
    /// (classes and enums by `qualified_name`): what a generic function is
    /// instantiated with.
    pub trait BamlType {
        fn baml_type() -> serde_json::Value;
    }

    /// The typed form, host → library.
    pub trait Encode {
        /// The type writes its own presence byte (`Option<_>`, `json`, a
        /// union with a nullable member): an optional of it is the same one
        /// optional, as the library lays it out (`T?` with `T = int?` is
        /// one presence byte).
        const NULLABLE: bool = false;
        fn encode(&self, w: &mut Writer<'_>);

        /// Encodes a contiguous slice of `Self` as a BAML list. Scalar types
        /// override this with a bulk fast path.
        #[inline]
        fn encode_slice(slice: &[Self], w: &mut Writer<'_>)
        where
            Self: Sized,
        {
            w.count(slice.len());
            for item in slice {
                item.encode(w);
            }
        }
    }

    /// The typed form, library → host.
    pub trait Decode: Sized {
        /// See [`Encode::NULLABLE`].
        const NULLABLE: bool = false;
        fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError>;

        /// Decodes a BAML list of `Self`. Scalar types override this with a
        /// single bounds check and bulk little-endian decoding.
        #[inline]
        fn decode_vec(r: &mut Reader<'_>) -> Result<Vec<Self>, DecodeError> {
            let n = r.count()?;
            let mut items = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                items.push(Self::decode(r)?);
            }
            Ok(items)
        }
    }

    /// The self-describing form, host → library (union members).
    pub trait EncodeDynamic {
        fn encode_dynamic(&self, w: &mut Writer<'_>);
    }

    /// The self-describing form, library → host: a value BAML passed to a
    /// callback, a callback's or a function value's result, a thrown value.
    /// `Ok(None)` when the value is not of this type (the caller may read
    /// it again as another type from the same position).
    pub trait FromDynamic: Sized {
        fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError>;
    }

    /// How an error a callback returns crosses back into BAML: a BAML value
    /// is thrown (reply status 1, self-describing); a host error the
    /// library made a `baml.errors.HostCallable` for is raised again (status
    /// 2). Returns the reply status.
    pub trait Throw {
        fn throw(&self, w: &mut Writer<'_>) -> u32;
    }

    impl<T: EncodeDynamic> Throw for T {
        fn throw(&self, w: &mut Writer<'_>) -> u32 {
            self.encode_dynamic(w);
            super::host::REPLY_THREW
        }
    }

    /// A union read from its member index (library → host), the index
    /// already taken. A union member that is itself a union (through an
    /// alias) takes a run of the outer union's indexes and decodes here.
    pub trait DecodeMember: Sized {
        fn decode_member(index: u32, r: &mut Reader<'_>) -> Result<Self, DecodeError>;
    }

    /// A generated union enum at an optional site (`Option<U>`).
    ///
    /// Most unions are a member index (library → host) or self-describing
    /// (host → library) after the optional's presence byte. A union with a
    /// member that is itself nullable (`type OIS = (int | string)?`,
    /// `OIS | bool`) carries the presence byte itself: the library describes
    /// it as an optional union, and a `None` inside a member is its null.
    /// A generated union in the member form (tag 16, host → library): the
    /// index of its value's member in its own flat member list, and that
    /// member's typed value. A union arm that is a union itself maps its
    /// own index to the outer union's.
    pub trait EncodeMember {
        fn member(&self) -> u32;
        fn encode_member_value(&self, w: &mut Writer<'_>);
    }

    impl<T: EncodeMember + ?Sized> EncodeMember for Box<T> {
        #[inline]
        fn member(&self) -> u32 {
            (**self).member()
        }
        #[inline]
        fn encode_member_value(&self, w: &mut Writer<'_>) {
            (**self).encode_member_value(w);
        }
    }

    pub trait Union: Encode + EncodeDynamic + Decode + DecodeMember {
        /// Writes a present value at an optional site.
        fn encode_present(&self, w: &mut Writer<'_>) {
            w.bool(true);
            self.encode(w);
        }

        /// Reads a present value at an optional site (presence byte taken).
        fn decode_present(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
            let index = r.u32()?;
            Self::decode_member(index, r)
        }
    }

    /// The union inside a nullable alias (`Option<IntOrString>` for
    /// `type OIS = (int | string)?`).
    pub trait NullableUnion {
        type Inner;
    }

    impl<T> NullableUnion for Option<T> {
        type Inner = T;
    }

    impl<T: Encode + ?Sized> Encode for Box<T> {
        const NULLABLE: bool = T::NULLABLE;
        #[inline]
        fn encode(&self, w: &mut Writer<'_>) {
            (**self).encode(w);
        }
    }

    impl<T: Decode> Decode for Box<T> {
        const NULLABLE: bool = T::NULLABLE;
        #[inline]
        fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
            T::decode(r).map(Box::new)
        }
    }

    impl<T: EncodeDynamic + ?Sized> EncodeDynamic for Box<T> {
        #[inline]
        fn encode_dynamic(&self, w: &mut Writer<'_>) {
            (**self).encode_dynamic(w);
        }
    }

    // A union reached through recursion is boxed (`Option<Box<IntOrNode>>`
    // for `class Node { v: (int | Node)? }`): the box reads and writes as the
    // union it holds.
    impl<T: DecodeMember> DecodeMember for Box<T> {
        #[inline]
        fn decode_member(index: u32, r: &mut Reader<'_>) -> Result<Self, DecodeError> {
            T::decode_member(index, r).map(Box::new)
        }
    }

    impl<T: Union> Union for Box<T> {
        #[inline]
        fn encode_present(&self, w: &mut Writer<'_>) {
            (**self).encode_present(w);
        }

        #[inline]
        fn decode_present(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
            T::decode_present(r).map(Box::new)
        }
    }

    impl<T: NullableUnion> NullableUnion for Box<T> {
        type Inner = T::Inner;
    }

    /// A generated union that carries its own presence byte because one of
    /// its members is nullable: its null value, and whether a value is it.
    pub trait Nullable {
        fn null_value() -> Self;
        fn is_null(&self) -> bool;
    }

    impl<T: Nullable> Nullable for Box<T> {
        #[inline]
        fn null_value() -> Self {
            Box::new(T::null_value())
        }

        #[inline]
        fn is_null(&self) -> bool {
            (**self).is_null()
        }
    }
}
