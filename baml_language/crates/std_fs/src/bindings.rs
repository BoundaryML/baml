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
    pub use ::std_common_bindings::fs::{DirEntry, Metadata, MkdirOptions, Mode, Whence};
    #[derive(Debug)]
    pub enum OpenError {
        InvalidArgument(crate::bindings::errors::InvalidArgument::Owned),
        Io(crate::bindings::errors::Io::Owned),
        Panic(crate::bindings::OwnedPanic),
    }
    impl ::core::convert::From<crate::bindings::errors::InvalidArgument::Owned> for OpenError {
        fn from(err: crate::bindings::errors::InvalidArgument::Owned) -> Self {
            Self::InvalidArgument(err)
        }
    }
    impl ::core::convert::From<crate::bindings::errors::Io::Owned> for OpenError {
        fn from(err: crate::bindings::errors::Io::Owned) -> Self {
            Self::Io(err)
        }
    }
    impl ::core::convert::From<crate::bindings::OwnedPanic> for OpenError {
        fn from(panic: crate::bindings::OwnedPanic) -> Self {
            Self::Panic(panic)
        }
    }
    unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for OpenError {
        unsafe fn into_thrown_raw(
            self,
            ctx: *mut ::baml_native_rt::BamlCtx,
        ) -> (::baml_native_rt::__glue::RawVal, bool) {
            match self {
                Self::InvalidArgument(err) => (
                    unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                    false,
                ),
                Self::Io(err) => (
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
    pub enum ReadError {
        Io(crate::bindings::errors::Io::Owned),
        ParseError(crate::bindings::errors::ParseError::Owned),
        Panic(crate::bindings::OwnedPanic),
    }
    impl ::core::convert::From<crate::bindings::errors::Io::Owned> for ReadError {
        fn from(err: crate::bindings::errors::Io::Owned) -> Self {
            Self::Io(err)
        }
    }
    impl ::core::convert::From<crate::bindings::errors::ParseError::Owned> for ReadError {
        fn from(err: crate::bindings::errors::ParseError::Owned) -> Self {
            Self::ParseError(err)
        }
    }
    impl ::core::convert::From<crate::bindings::OwnedPanic> for ReadError {
        fn from(panic: crate::bindings::OwnedPanic) -> Self {
            Self::Panic(panic)
        }
    }
    unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for ReadError {
        unsafe fn into_thrown_raw(
            self,
            ctx: *mut ::baml_native_rt::BamlCtx,
        ) -> (::baml_native_rt::__glue::RawVal, bool) {
            match self {
                Self::Io(err) => (
                    unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                    false,
                ),
                Self::ParseError(err) => (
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
    pub enum ChmodError {
        InvalidArgument(crate::bindings::errors::InvalidArgument::Owned),
        Io(crate::bindings::errors::Io::Owned),
        Panic(crate::bindings::OwnedPanic),
    }
    impl ::core::convert::From<crate::bindings::errors::InvalidArgument::Owned> for ChmodError {
        fn from(err: crate::bindings::errors::InvalidArgument::Owned) -> Self {
            Self::InvalidArgument(err)
        }
    }
    impl ::core::convert::From<crate::bindings::errors::Io::Owned> for ChmodError {
        fn from(err: crate::bindings::errors::Io::Owned) -> Self {
            Self::Io(err)
        }
    }
    impl ::core::convert::From<crate::bindings::OwnedPanic> for ChmodError {
        fn from(panic: crate::bindings::OwnedPanic) -> Self {
            Self::Panic(panic)
        }
    }
    unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for ChmodError {
        unsafe fn into_thrown_raw(
            self,
            ctx: *mut ::baml_native_rt::BamlCtx,
        ) -> (::baml_native_rt::__glue::RawVal, bool) {
            match self {
                Self::InvalidArgument(err) => (
                    unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                    false,
                ),
                Self::Io(err) => (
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
    pub enum MakeTempDirError {
        InvalidArgument(crate::bindings::errors::InvalidArgument::Owned),
        Io(crate::bindings::errors::Io::Owned),
        Panic(crate::bindings::OwnedPanic),
    }
    impl ::core::convert::From<crate::bindings::errors::InvalidArgument::Owned> for MakeTempDirError {
        fn from(err: crate::bindings::errors::InvalidArgument::Owned) -> Self {
            Self::InvalidArgument(err)
        }
    }
    impl ::core::convert::From<crate::bindings::errors::Io::Owned> for MakeTempDirError {
        fn from(err: crate::bindings::errors::Io::Owned) -> Self {
            Self::Io(err)
        }
    }
    impl ::core::convert::From<crate::bindings::OwnedPanic> for MakeTempDirError {
        fn from(panic: crate::bindings::OwnedPanic) -> Self {
            Self::Panic(panic)
        }
    }
    unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for MakeTempDirError {
        unsafe fn into_thrown_raw(
            self,
            ctx: *mut ::baml_native_rt::BamlCtx,
        ) -> (::baml_native_rt::__glue::RawVal, bool) {
            match self {
                Self::InvalidArgument(err) => (
                    unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                    false,
                ),
                Self::Io(err) => (
                    unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                    false,
                ),
                Self::Panic(panic) => unsafe {
                    ::baml_native_rt::__glue::__IntoThrownRawVal::into_thrown_raw(panic, ctx)
                },
            }
        }
    }
    pub trait Rust {
        fn open(
            path: ::std::string::String,
            mode: crate::bindings::fs::Mode,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<crate::fs::File, OpenError>,
        > + ::core::marker::Send;
        fn exists(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                bool,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn remove(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                (),
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn size(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                i64,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn read(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<::std::string::String, ReadError>,
        > + ::core::marker::Send;
        fn write_bytes(
            path: ::std::string::String,
            content: ::std::vec::Vec<u8>,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                i64,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn read_dir(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                ::std::vec::Vec<crate::bindings::fs::DirEntry::Owned>,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn mkdir(
            path: ::std::string::String,
            options: crate::bindings::fs::MkdirOptions::Owned,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                (),
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn remove_dir(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                (),
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn remove_dir_all(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                (),
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn chmod(
            path: ::std::string::String,
            mode: i64,
        ) -> impl ::core::future::Future<Output = ::core::result::Result<(), ChmodError>>
        + ::core::marker::Send;
        fn symlink(
            target: ::std::string::String,
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                (),
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn metadata(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                crate::bindings::fs::Metadata::Owned,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn rename(
            source: ::std::string::String,
            destination: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                (),
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn canonicalize(
            path: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                ::std::string::String,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn write_atomic(
            path: ::std::string::String,
            content: ::std::vec::Vec<u8>,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                (),
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
        fn make_temp_dir(
            prefix: ::std::string::String,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<::std::string::String, MakeTempDirError>,
        > + ::core::marker::Send;
        fn lock(
            path: ::std::string::String,
            timeout_ms: i64,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                crate::fs::Lock,
                crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
            >,
        > + ::core::marker::Send;
    }
    pub mod File {
        pub use ::std_common_bindings::fs::File::*;
        #[derive(Debug)]
        pub enum SeekFromError {
            InvalidArgument(crate::bindings::errors::InvalidArgument::Owned),
            Io(crate::bindings::errors::Io::Owned),
            Panic(crate::bindings::OwnedPanic),
        }
        impl ::core::convert::From<crate::bindings::errors::InvalidArgument::Owned> for SeekFromError {
            fn from(err: crate::bindings::errors::InvalidArgument::Owned) -> Self {
                Self::InvalidArgument(err)
            }
        }
        impl ::core::convert::From<crate::bindings::errors::Io::Owned> for SeekFromError {
            fn from(err: crate::bindings::errors::Io::Owned) -> Self {
                Self::Io(err)
            }
        }
        impl ::core::convert::From<crate::bindings::OwnedPanic> for SeekFromError {
            fn from(panic: crate::bindings::OwnedPanic) -> Self {
                Self::Panic(panic)
            }
        }
        unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for SeekFromError {
            unsafe fn into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    Self::InvalidArgument(err) => (
                        unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(err, ctx) },
                        false,
                    ),
                    Self::Io(err) => (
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
            fn _read(
                &self,
                limit: i64,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    ::core::option::Option<::std::vec::Vec<u8>>,
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn _bytes(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    ::std::vec::Vec<u8>,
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
            fn seek_from(
                &self,
                whence: crate::bindings::fs::Whence,
                offset: i64,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<i64, SeekFromError>,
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
            fn _flush(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    (),
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
        }
    }
    pub mod Lock {
        pub use ::std_common_bindings::fs::Lock::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn close(&self) -> impl ::core::future::Future<Output = ()> + ::core::marker::Send;
        }
    }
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
