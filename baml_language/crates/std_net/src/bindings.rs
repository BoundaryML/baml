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
    AsyncType, BigInt, Bigint, Bool, Bytes, BytesLease, Float, FromBaml, Func, Gc, GcThrow, Int,
    Map, MapBuilder, Null, OwnedPanic, OwnedThrow, Panic, Ref, Root, RustClassBacking, SmallStr,
    Str, String, TaggedString, Thrown, ToBaml, Type, Uint8Array, ValueKind,
};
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
    pub use ::std_common_bindings::hash::DefaultHasher;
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
    pub use ::std_common_bindings::net::Datagram;
    pub mod TcpListener {
        pub use ::std_common_bindings::net::TcpListener::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn bind(
                addr: ::std::string::String,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    Self,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn accept(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    crate::net::TcpStream,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn local_addr(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    ::std::string::String,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn close(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    (),
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
        }
    }
    pub mod TcpStream {
        pub use ::std_common_bindings::net::TcpStream::*;
        #[derive(Debug)]
        pub enum ConnectError {
            Io(crate::bindings::errors::Io::Owned),
            Timeout(crate::bindings::errors::Timeout::Owned),
            Panic(crate::bindings::OwnedPanic),
        }
        impl ::core::convert::From<crate::bindings::errors::Io::Owned> for ConnectError {
            fn from(err: crate::bindings::errors::Io::Owned) -> Self {
                Self::Io(err)
            }
        }
        impl ::core::convert::From<crate::bindings::errors::Timeout::Owned> for ConnectError {
            fn from(err: crate::bindings::errors::Timeout::Owned) -> Self {
                Self::Timeout(err)
            }
        }
        impl ::core::convert::From<crate::bindings::OwnedPanic> for ConnectError {
            fn from(panic: crate::bindings::OwnedPanic) -> Self {
                Self::Panic(panic)
            }
        }
        unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for ConnectError {
            unsafe fn into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    Self::Io(err) => (
                        unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                        false,
                    ),
                    Self::Timeout(err) => (
                        unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                        false,
                    ),
                    Self::Panic(panic) => unsafe {
                        ::baml_native_rt::__glue::__IntoThrownRawVal::into_thrown_raw(panic, ctx)
                    },
                }
            }
        }
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn _connect(
                addr: ::std::string::String,
                timeout_nanos: crate::bindings::__rt::BigInt,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<Self, ConnectError>,
            > + ::core::marker::Send;
            fn _read(
                &self,
                limit: i64,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    ::core::option::Option<::std::vec::Vec<u8>>,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn _write_some(
                &self,
                data: ::std::vec::Vec<u8>,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    i64,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn close(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    (),
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
        }
    }
    pub mod UdpSocket {
        pub use ::std_common_bindings::net::UdpSocket::*;
        #[derive(Debug)]
        pub enum SendToError {
            Io(crate::bindings::errors::Io::Owned),
            Timeout(crate::bindings::errors::Timeout::Owned),
            Panic(crate::bindings::OwnedPanic),
        }
        impl ::core::convert::From<crate::bindings::errors::Io::Owned> for SendToError {
            fn from(err: crate::bindings::errors::Io::Owned) -> Self {
                Self::Io(err)
            }
        }
        impl ::core::convert::From<crate::bindings::errors::Timeout::Owned> for SendToError {
            fn from(err: crate::bindings::errors::Timeout::Owned) -> Self {
                Self::Timeout(err)
            }
        }
        impl ::core::convert::From<crate::bindings::OwnedPanic> for SendToError {
            fn from(panic: crate::bindings::OwnedPanic) -> Self {
                Self::Panic(panic)
            }
        }
        unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for SendToError {
            unsafe fn into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    Self::Io(err) => (
                        unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                        false,
                    ),
                    Self::Timeout(err) => (
                        unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                        false,
                    ),
                    Self::Panic(panic) => unsafe {
                        ::baml_native_rt::__glue::__IntoThrownRawVal::into_thrown_raw(panic, ctx)
                    },
                }
            }
        }
        #[derive(Debug)]
        pub enum RecvFromError {
            Io(crate::bindings::errors::Io::Owned),
            Timeout(crate::bindings::errors::Timeout::Owned),
            Panic(crate::bindings::OwnedPanic),
        }
        impl ::core::convert::From<crate::bindings::errors::Io::Owned> for RecvFromError {
            fn from(err: crate::bindings::errors::Io::Owned) -> Self {
                Self::Io(err)
            }
        }
        impl ::core::convert::From<crate::bindings::errors::Timeout::Owned> for RecvFromError {
            fn from(err: crate::bindings::errors::Timeout::Owned) -> Self {
                Self::Timeout(err)
            }
        }
        impl ::core::convert::From<crate::bindings::OwnedPanic> for RecvFromError {
            fn from(panic: crate::bindings::OwnedPanic) -> Self {
                Self::Panic(panic)
            }
        }
        unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for RecvFromError {
            unsafe fn into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    Self::Io(err) => (
                        unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                        false,
                    ),
                    Self::Timeout(err) => (
                        unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                        false,
                    ),
                    Self::Panic(panic) => unsafe {
                        ::baml_native_rt::__glue::__IntoThrownRawVal::into_thrown_raw(panic, ctx)
                    },
                }
            }
        }
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn bind(
                addr: ::std::string::String,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    Self,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn local_addr(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    ::std::string::String,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn _send_to(
                &self,
                data: ::std::vec::Vec<u8>,
                addr: ::std::string::String,
                timeout_nanos: crate::bindings::__rt::BigInt,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<i64, SendToError>,
            > + ::core::marker::Send;
            fn _recv_from(
                &self,
                timeout_nanos: crate::bindings::__rt::BigInt,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    crate::bindings::net::Datagram::Owned,
                    RecvFromError,
                >,
            > + ::core::marker::Send;
            fn close(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    (),
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
        }
    }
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
