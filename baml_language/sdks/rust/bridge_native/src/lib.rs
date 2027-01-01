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
pub mod realized_ty;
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
    DecodeMapKey, FnRef, FutureAwait, FutureRef, ListRef, MapRef, ObjectHandle, RefObject,
    SlotInput, TupleRef, WeakHandle, WeakRef, handle_kind,
};
pub use host::{HostCallable, HostCallback, HostValue, markers};
// reexports
pub use indexmap::IndexMap;
#[doc(hidden)]
pub use json::{decode_json, decode_json_from_handle, encode_json};
#[doc(hidden)]
pub use library::Linked;
pub use library::{AbiInfo, FunctionDecl, Library, LibrarySlot, Program, TypeDecl};
pub use num_bigint::BigInt;
pub use realized_ty::{
    Freshness, FunctionParamMode, FunctionParamTy, Literal, RealizedTy, WireHead,
    decode_realized_ty,
};
pub use serde_json;
pub use sysops::{
    EnvHandler, EnvMode, EnvProvider, HttpClient, HttpError, HttpHandler, HttpMode, HttpRequest,
    HttpResponse, InitConfig, OutputMode, RawSysopHandler, SysopCompleter, SysopKind, SysopPolicy,
};
#[doc(hidden)]
pub use typed::{literal_type, named_type, union_type};
pub use value::{Value, decode_dynamic, encode_dynamic};
pub use wire::{Reader, Writer, tag};

/// The bound of a type parameter of a generic function or class
/// (`baml_bridge::BamlValue`): a Rust type that has a BAML type (given to
/// the library to instantiate the function) and flat Format v7 codecs.
/// Every BAML-shaped Rust type has it: primitives, inline leaves (`String`,
/// `Vec<u8>`, `BigInt`), `Option`, `ListRef`, `MapRef`, `TupleRef`,
/// `FutureRef`, `FnRef`, `Value`, `Json`, `HostValue`, and every generated
/// class, enum and union.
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
pub trait BamlThrows: codec::BamlType + codec::FromDynamic + Send + 'static {}

impl<T: codec::BamlType + codec::FromDynamic + Send + 'static> BamlThrows for T {}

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
    /// instantiated with, plus its canonical [`RealizedTy`](super::RealizedTy)
    /// for deterministic handle validation and union arm matching.
    pub trait BamlType {
        fn baml_type() -> serde_json::Value;

        /// Canonical `RealizedTy` for this Rust type within `linked`.
        fn realized_ty(_linked: &super::library::Linked) -> super::realized_ty::RealizedTy {
            super::realized_ty::RealizedTy::Unknown
        }

        /// Whether a handle whose concrete runtime type is `actual` inhabits `Self`.
        ///
        /// Default: exact structural equality (`actual.matches_expected(&Self::realized_ty(linked))`).
        /// Overridden by unions, `Json`, `Option<T>`, and `Value` (`unknown`).
        fn matches_handle_ty(
            linked: &super::library::Linked,
            actual: &super::realized_ty::RealizedTy,
        ) -> bool {
            actual.matches_expected(&Self::realized_ty(linked))
        }

        /// Whether live handle `hid` (with optional session `rtid` and canonical `actual` type)
        /// inhabits `Self`. Interface handles override this to check runtime conformance via
        /// session-cached `baml_lib_handle_is_type`.
        fn matches_handle_id(
            linked: &super::library::Linked,
            _hid: u64,
            _rtid: Option<u32>,
            actual: &super::realized_ty::RealizedTy,
        ) -> bool {
            Self::matches_handle_ty(linked, actual)
        }

        /// Whether an inline leaf wire slot tag (`tag::INT`, `tag::STRING`, etc.)
        /// can be decoded as `Self`. Used by generic unions (`Either<L, R>`).
        fn matches_leaf_tag(_tag: u8) -> bool {
            false
        }

        /// Whether an inline leaf wire slot tag matches `Self` exactly without
        /// widening (`f64`/`BigInt` accepting `tag::INT`) or acting as a
        /// catch-all (`Value`/`Json`).
        ///
        /// Defaults to [`Self::matches_leaf_tag`]; widening and catch-all types
        /// override this so exact matches (such as `T = i64` in `T | float`)
        /// run before widening conversions.
        fn matches_exact_leaf_tag(tag: u8) -> bool {
            Self::matches_leaf_tag(tag)
        }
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

        /// Constructs `Self` from an already-validated, already-adopted
        /// `REF_HANDLE` and its resolved [`RealizedTy`](super::RealizedTy).
        /// Called by deterministic union decoders after
        /// [`BamlType::matches_handle_ty`] returned `true`.
        fn from_resolved_handle(
            _linked: std::sync::Arc<super::library::Linked>,
            _handle: super::Handle,
            _kind: u8,
            _rtid: u32,
            _actual: std::sync::Arc<super::realized_ty::RealizedTy>,
        ) -> Result<Self, DecodeError> {
            Err(DecodeError::WrongType {
                expected: std::any::type_name::<Self>(),
                got: "a handle",
            })
        }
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
}
