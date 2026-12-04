//! `baml_native`: the runtime of generated Rust SDKs on the native back end
//! (`backend = "native"` in a `[generator.x]` section of `baml.toml`).
//!
//! The generated SDK calls a BAML program compiled with
//! `baml pack --native --shared`. Values cross as bytes in the library's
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
pub mod error;
mod library;
#[cfg(test)]
mod tests;
mod value;
mod wire;

pub use error::{ArgumentError, DecodeError, EncodeError, Error, SdkError, ThrownValue};
// reexports
pub use indexmap::IndexMap;
pub use library::{FunctionDecl, Library, LibrarySlot, Program, TypeDecl};
pub use num_bigint::BigInt;
pub use serde_json;
pub use value::{Value, decode_dynamic, encode_dynamic};
pub use wire::{Reader, Writer, tag};

/// The bound generic code over BAML values names. Kept for source
/// compatibility with `baml_bridge::BamlValue`; the native back end does not
/// generate generic functions or classes yet.
pub trait BamlValue {}

impl<T: ?Sized> BamlValue for T {}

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
    use crate::{DecodeError, Reader, Writer};

    /// The typed form, host → library.
    pub trait Encode {
        fn encode(&self, w: &mut Writer<'_>);
    }

    /// The typed form, library → host.
    pub trait Decode: Sized {
        fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
    }

    /// The self-describing form, host → library (union members).
    pub trait EncodeDynamic {
        fn encode_dynamic(&self, w: &mut Writer<'_>);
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
    pub trait Union: Encode + EncodeDynamic + Decode + DecodeMember {
        /// Writes a present value at an optional site.
        fn encode_present(&self, w: &mut Writer<'_>) {
            w.bool(true);
            self.encode_dynamic(w);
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
        #[inline]
        fn encode(&self, w: &mut Writer<'_>) {
            (**self).encode(w);
        }
    }

    impl<T: Decode> Decode for Box<T> {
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
    // for `class Node { v (int | Node)? }`): the box reads and writes as the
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
