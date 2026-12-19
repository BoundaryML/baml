#![allow(
    non_snake_case,
    non_camel_case_types,
    dead_code,
    unused_imports,
    unused_variables,
    unused_unsafe,
    unsafe_code,
    unreachable_pub,
    clippy::all,
    clippy::pedantic,
    clippy::empty_structs_with_brackets,
    clippy::redundant_clone
)]
#[doc(hidden)]
pub use ::std_common_bindings::__rt;
pub use ::std_common_bindings::{
    Any, Array, ArrayBuilder, AsyncCx, AsyncGc, AsyncGcThrow, AsyncPanic, AsyncRoot, AsyncThrown,
    AsyncType, BigInt, Bool, Bytes, BytesLease, FromBaml, Func, Gc, GcThrow, Map, MapBuilder, Null,
    OwnedPanic, OwnedThrow, Panic, Ref, Root, RustClassBacking, SmallStr, Str, TaggedString,
    Thrown, ToBaml, Type, ValueKind,
};
pub mod Bigint {
    pub use ::std_common_bindings::Bigint::*;
    pub trait Rust {
        fn isqrt(
            this: crate::bindings::__rt::BigInt,
        ) -> ::core::result::Result<
            crate::bindings::__rt::BigInt,
            crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
        >;
        fn pow<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            this: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bigint>,
            exp: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bigint>,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bigint>,
            crate::bindings::Panic<'s>,
        >;
        fn ilog(
            this: crate::bindings::__rt::BigInt,
            base: crate::bindings::__rt::BigInt,
        ) -> ::core::result::Result<
            crate::bindings::__rt::BigInt,
            crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
        >;
        fn to_int(
            this: crate::bindings::__rt::BigInt,
        ) -> ::core::result::Result<
            i64,
            crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
        >;
        fn parse(
            text: &str,
        ) -> ::core::result::Result<
            crate::bindings::__rt::BigInt,
            crate::bindings::OwnedThrow<crate::bindings::errors::ParseError::Owned>,
        >;
        fn _random_byte_count(
            lower: crate::bindings::__rt::BigInt,
            upper: crate::bindings::__rt::BigInt,
        ) -> i64;
        fn _random_in_range(
            draw: &[u8],
            lower: crate::bindings::__rt::BigInt,
            upper: crate::bindings::__rt::BigInt,
        ) -> crate::bindings::__rt::BigInt;
    }
}
pub mod Float {
    pub use ::std_common_bindings::Float::*;
    pub trait Rust {
        fn signum(this: f64) -> f64;
        fn round(this: f64) -> f64;
        fn pow(this: f64, exp: f64) -> f64;
        fn log(this: f64, base: f64) -> f64;
        fn log10(this: f64) -> f64;
        fn cbrt(this: f64) -> f64;
        fn hypot(this: f64, other: f64) -> f64;
        fn sin(this: f64) -> f64;
        fn cos(this: f64) -> f64;
        fn tan(this: f64) -> f64;
        fn asin(this: f64) -> f64;
        fn acos(this: f64) -> f64;
        fn atan(this: f64) -> f64;
        fn atan2(this: f64, other: f64) -> f64;
        fn sinh(this: f64) -> f64;
        fn cosh(this: f64) -> f64;
        fn tanh(this: f64) -> f64;
        fn asinh(this: f64) -> f64;
        fn acosh(this: f64) -> f64;
        fn atanh(this: f64) -> f64;
        fn parse(
            text: &str,
        ) -> ::core::result::Result<
            f64,
            crate::bindings::OwnedThrow<crate::bindings::errors::ParseError::Owned>,
        >;
    }
}
pub mod Int {
    pub use ::std_common_bindings::Int::*;
    pub trait Rust {
        fn parse(
            text: &str,
        ) -> ::core::result::Result<
            i64,
            crate::bindings::OwnedThrow<crate::bindings::errors::ParseError::Owned>,
        >;
    }
}
pub mod String {
    pub use ::std_common_bindings::String::*;
    pub trait Rust {
        fn to_lower_case(this: &str) -> ::std::string::String;
        fn to_upper_case(this: &str) -> ::std::string::String;
        fn trim(this: &str) -> ::std::string::String;
        fn trim_start(this: &str) -> ::std::string::String;
        fn trim_end(this: &str) -> ::std::string::String;
        fn includes(this: &str, search: &str) -> bool;
        fn starts_with(this: &str, prefix: &str) -> bool;
        fn ends_with(this: &str, suffix: &str) -> bool;
        fn split(this: &str, delimiter: &str) -> ::std::vec::Vec<::std::string::String>;
        fn lines(this: &str) -> ::std::vec::Vec<::std::string::String>;
        fn index_of(this: &str, search: &str) -> ::core::option::Option<i64>;
        fn last_index_of(this: &str, search: &str) -> ::core::option::Option<i64>;
        fn code_point_at(this: &str, index: i64) -> ::core::option::Option<i64>;
        fn _replace_literal(this: &str, search: &str, replacement: &str) -> ::std::string::String;
        fn _replace_all_literal(
            this: &str,
            search: &str,
            replacement: &str,
        ) -> ::std::string::String;
        fn is_numeric(this: &str) -> bool;
        fn is_alphabetic(this: &str) -> bool;
        fn is_alphanumeric(this: &str) -> bool;
        fn is_uppercase(this: &str) -> bool;
        fn is_lowercase(this: &str) -> bool;
        fn is_whitespace(this: &str) -> bool;
        fn is_control(this: &str) -> bool;
        fn is_graphic(this: &str) -> bool;
        fn is_ascii(this: &str) -> bool;
        fn is_ascii_numeric(this: &str) -> bool;
        fn is_ascii_alphabetic(this: &str) -> bool;
        fn is_ascii_alphanumeric(this: &str) -> bool;
        fn is_ascii_uppercase(this: &str) -> bool;
        fn is_ascii_lowercase(this: &str) -> bool;
        fn is_ascii_whitespace(this: &str) -> bool;
        fn is_ascii_control(this: &str) -> bool;
        fn is_ascii_graphic(this: &str) -> bool;
        fn is_ascii_hex(this: &str) -> bool;
        fn to_code_points(this: &str) -> ::std::vec::Vec<i64>;
        fn from_code_points(
            unicode: ::std::vec::Vec<i64>,
        ) -> ::core::result::Result<
            ::std::string::String,
            crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
        >;
    }
}
pub mod Uint8Array {
    pub use ::std_common_bindings::Uint8Array::*;
    pub trait Rust {
        fn from_hex(
            hex: &str,
        ) -> ::core::result::Result<
            ::std::vec::Vec<u8>,
            crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
        >;
        fn to_hex(this: &[u8]) -> ::std::string::String;
        fn from_base64(
            base64: &str,
        ) -> ::core::result::Result<
            ::std::vec::Vec<u8>,
            crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
        >;
        fn to_base64(this: &[u8]) -> ::std::string::String;
    }
}
pub mod archive {
    pub use ::std_common_bindings::archive::Format;
}
pub mod crypto {
    pub use ::std_common_bindings::crypto::{
        Aes128GcmSiv, Aes256GcmSiv, ChaCha20Poly1305, DecryptionFailure, Sha256, XChaCha20Poly1305,
    };
}
pub mod csv {
    pub use ::std_common_bindings::csv::{
        _Headers, _NeedData, _ReaderState, _Skip, _WriterState, Bom, Encoding, Error, ErrorKind,
        OnError, Position, QuoteStyle, Ragged, Reader, ReaderOptions, Record, Rows, Terminator,
        Trim, Writer, WriterOptions,
    };
}
pub mod env {
    pub use ::std_common_bindings::env::Ref;
}
pub mod errors {
    pub use ::std_common_bindings::errors::{
        AccessError, CompilationError, Context, GenericSdkError, HostCallable, InvalidArgument, Io,
        LlmClient, ParseError, RenderPrompt, StackFrame, StackTrace, Timeout, TypeMismatch,
        UnknownError, Unsupported,
    };
}
pub mod fs {
    pub use ::std_common_bindings::fs::{
        DirEntry, File, Lock, Metadata, MkdirOptions, Mode, Whence,
    };
}
pub mod future {
    pub use ::std_common_bindings::future::{AllFailed, Failure, Future, Panicked, State, Success};
}
pub mod glob {
    pub use ::std_common_bindings::glob::{Glob, ScanOptions};
}
pub mod hash {
    pub mod DefaultHasher {
        pub use ::std_common_bindings::hash::DefaultHasher::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn new<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::hash::DefaultHasher::Instance>,
                crate::bindings::Panic<'s>,
            >;
            fn _write<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                bytes: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bytes>,
            ) -> ::core::result::Result<(), crate::bindings::Panic<'s>>;
            fn _finish<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<i64, crate::bindings::Panic<'s>>;
        }
    }
}
pub mod host {
    pub use ::std_common_bindings::host::Value;
}
pub mod http {
    pub use ::std_common_bindings::http::{
        _ResponseBody, _ServerState, _SseState, _TlsKeys, _Upgraded, Request, Response, Server,
        ServerRequest, SseStream, TlsConfig,
    };
}
pub mod iter {
    pub use ::std_common_bindings::iter::{
        ArrayIterator, Chain, Done, Enumerate, Filter, FilterMap, FlatMap, Flatten, Map,
        MapIterator, Peekable, Range, Repeat, Skip, SkipWhile, StepBy, Take, TakeWhile, Zip,
    };
}
pub mod json {
    pub use ::std_common_bindings::json::{
        DecodeError, Naming, ParseError, PathError, SerializationError,
    };
}
pub mod media {
    pub use ::std_common_bindings::media::{_Envelope, Audio, Image, Pdf, Video};
}
pub mod net {
    pub use ::std_common_bindings::net::{Datagram, TcpListener, TcpStream, UdpSocket};
}
pub mod ops {
    pub use ::std_common_bindings::ops::Ordering;
}
pub mod panics {
    pub use ::std_common_bindings::panics::{
        AllocFailure, AssertionFailed, Cancelled, DivisionByZero, Exit, HostContractViolation,
        HostUnavailable, IndexOutOfBounds, InvalidFieldAccess, MapKeyNotFound, NegativeBitShift,
        SdkPanic, StackOverflow, Todo, Unreachable, UserPanic,
    };
}
pub mod path {
    pub trait Rust {
        fn join(
            parts: ::std::vec::Vec<::std::string::String>,
        ) -> impl ::core::future::Future<Output = ::std::string::String> + ::core::marker::Send;
        fn parent(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<Output = ::core::option::Option<::std::string::String>>
        + ::core::marker::Send;
        fn is_absolute(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<Output = bool> + ::core::marker::Send;
        fn _absolute(
            path: ::std::string::String,
            base: ::core::option::Option<::std::string::String>,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                ::std::string::String,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
    }
}
pub mod random {
    pub use ::std_common_bindings::random::{ChaCha20, SystemRandom, Xoshiro256PlusPlus};
}
pub mod reflect {
    pub use ::std_common_bindings::reflect::{
        Arg, Array, Class, CompileArtifact, Diagnostic, DiagnosticAnnotation, DiagnosticHighlight,
        DiagnosticRelatedInfo, Enum, Function, Interface, InvalidArgumentError, Kind, Literal, Map,
        Meta, Package, Phase, Primitive, Severity, Signature, Span, Tuple, Type, Union, WithMeta,
    };
    pub mod class {
        pub use ::std_common_bindings::reflect::class::{
            _BuilderState, _PendingOp, Builder, Field, PendingType,
        };
    }
    pub mod r#enum {
        pub use ::std_common_bindings::reflect::r#enum::Value;
    }
    pub mod errors {
        pub use ::std_common_bindings::reflect::errors::{
            CompilationError, InvalidArgument, NotFound, TypeMismatch,
        };
    }
    pub mod function {
        pub use ::std_common_bindings::reflect::function::Parameter;
    }
    pub mod interface {
        pub use ::std_common_bindings::reflect::interface::Implementation;
    }
}
pub mod regex {
    pub use ::std_common_bindings::regex::{Error, ErrorKind, Group, Match, Regex};
}
pub mod sap {
    pub use ::std_common_bindings::sap::{_NoYield, _ParseCache, _Rejected};
}
pub mod spawn {
    pub use ::std_common_bindings::spawn::{CancelToken, Plan, Root, TaskId};
}
pub mod sync {
    pub use ::std_common_bindings::sync::{
        Channel, ChannelClosed, ChannelEmpty, ChannelFull, Permit, Semaphore, Ticket,
    };
}
pub mod sys {
    pub use ::std_common_bindings::sys::{
        _ProcessOptions, _SubprocessState, HostInfo, ProcessExit, ProcessOutput, ReadPipe,
        ReadPipeLines, Stdin, Subprocess, WritePipe,
    };
}
pub mod time {
    pub use ::std_common_bindings::time::{
        AmbiguousTimeError, Duration, Instant, PlainDate, PlainDateTime, PlainTime, TimeZoneOffset,
        UnknownTimezoneError, ZonedDateTime,
    };
}
pub mod toml {
    pub use ::std_common_bindings::toml::{ParseError, Table};
}
pub mod url {
    pub use ::std_common_bindings::url::{Domain, Error, ErrorKind, Ipv4, Ipv6, Origin, Url};
}
pub mod ws {
    pub use ::std_common_bindings::ws::{CloseEvent, WebSocket};
}
pub mod yaml {
    pub use ::std_common_bindings::yaml::ParseError;
}
