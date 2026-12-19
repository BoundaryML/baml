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
        _ProcessOptions, HostInfo, ProcessExit, ProcessOutput, ReadPipeLines, Stdin, Subprocess,
    };
    #[derive(Debug)]
    pub enum RunError<'s> {
        InvalidArgument(
            crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        ),
        Io(crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>),
        Timeout(crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Timeout::Instance>),
        Panic(crate::bindings::AsyncPanic<'s>),
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        > for RunError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        ) -> Self {
            Self::InvalidArgument(err)
        }
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>,
        > for RunError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>,
        ) -> Self {
            Self::Io(err)
        }
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Timeout::Instance>,
        > for RunError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Timeout::Instance>,
        ) -> Self {
            Self::Timeout(err)
        }
    }
    impl<'s> ::core::convert::From<crate::bindings::AsyncPanic<'s>> for RunError<'s> {
        fn from(panic: crate::bindings::AsyncPanic<'s>) -> Self {
            Self::Panic(panic)
        }
    }
    unsafe impl ::baml_native_rt::__glue::__AsyncIntoThrownRawVal for RunError<'_> {
        unsafe fn async_into_thrown_raw(
            self,
            ctx: *mut ::baml_native_rt::BamlCtx,
            op_ptr: *mut ::core::ffi::c_void,
        ) -> (::baml_native_rt::__glue::RawVal, bool) {
            match self {
                Self::InvalidArgument(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Io(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Timeout(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Panic(panic) => unsafe {
                    ::baml_native_rt::__glue::__AsyncIntoThrownRawVal::async_into_thrown_raw(
                        panic, ctx, op_ptr,
                    )
                },
            }
        }
    }
    #[derive(Debug)]
    pub enum ShellError<'s> {
        InvalidArgument(
            crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        ),
        Io(crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>),
        Timeout(crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Timeout::Instance>),
        Panic(crate::bindings::AsyncPanic<'s>),
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        > for ShellError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        ) -> Self {
            Self::InvalidArgument(err)
        }
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>,
        > for ShellError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>,
        ) -> Self {
            Self::Io(err)
        }
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Timeout::Instance>,
        > for ShellError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Timeout::Instance>,
        ) -> Self {
            Self::Timeout(err)
        }
    }
    impl<'s> ::core::convert::From<crate::bindings::AsyncPanic<'s>> for ShellError<'s> {
        fn from(panic: crate::bindings::AsyncPanic<'s>) -> Self {
            Self::Panic(panic)
        }
    }
    unsafe impl ::baml_native_rt::__glue::__AsyncIntoThrownRawVal for ShellError<'_> {
        unsafe fn async_into_thrown_raw(
            self,
            ctx: *mut ::baml_native_rt::BamlCtx,
            op_ptr: *mut ::core::ffi::c_void,
        ) -> (::baml_native_rt::__glue::RawVal, bool) {
            match self {
                Self::InvalidArgument(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Io(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Timeout(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Panic(panic) => unsafe {
                    ::baml_native_rt::__glue::__AsyncIntoThrownRawVal::async_into_thrown_raw(
                        panic, ctx, op_ptr,
                    )
                },
            }
        }
    }
    #[derive(Debug)]
    pub enum SubprocessError<'s> {
        InvalidArgument(
            crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        ),
        Io(crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>),
        Panic(crate::bindings::AsyncPanic<'s>),
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        > for SubprocessError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::errors::InvalidArgument::Instance,
            >,
        ) -> Self {
            Self::InvalidArgument(err)
        }
    }
    impl<'s>
        ::core::convert::From<
            crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>,
        > for SubprocessError<'s>
    {
        fn from(
            err: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::errors::Io::Instance>,
        ) -> Self {
            Self::Io(err)
        }
    }
    impl<'s> ::core::convert::From<crate::bindings::AsyncPanic<'s>> for SubprocessError<'s> {
        fn from(panic: crate::bindings::AsyncPanic<'s>) -> Self {
            Self::Panic(panic)
        }
    }
    unsafe impl ::baml_native_rt::__glue::__AsyncIntoThrownRawVal for SubprocessError<'_> {
        unsafe fn async_into_thrown_raw(
            self,
            ctx: *mut ::baml_native_rt::BamlCtx,
            op_ptr: *mut ::core::ffi::c_void,
        ) -> (::baml_native_rt::__glue::RawVal, bool) {
            match self {
                Self::InvalidArgument(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Io(err) => (
                    unsafe {
                        ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(err, ctx, op_ptr)
                    },
                    false,
                ),
                Self::Panic(panic) => unsafe {
                    ::baml_native_rt::__glue::__AsyncIntoThrownRawVal::async_into_thrown_raw(
                        panic, ctx, op_ptr,
                    )
                },
            }
        }
    }
    pub trait Rust {
        fn _run<'s>(
            cx: &mut crate::bindings::__rt::AsyncCx<'s>,
            program: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::__rt::Str>,
            args: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::__rt::Array<crate::bindings::__rt::Str>,
            >,
            options: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::sys::_ProcessOptions::Instance,
            >,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                crate::bindings::__rt::AsyncRoot<'s, crate::bindings::sys::ProcessOutput::Instance>,
                RunError<'s>,
            >,
        > + ::core::marker::Send;
        fn _shell<'s>(
            cx: &mut crate::bindings::__rt::AsyncCx<'s>,
            command: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::__rt::Str>,
            options: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::sys::_ProcessOptions::Instance,
            >,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                crate::bindings::__rt::AsyncRoot<'s, crate::bindings::sys::ProcessOutput::Instance>,
                ShellError<'s>,
            >,
        > + ::core::marker::Send;
        fn _subprocess<'s>(
            cx: &mut crate::bindings::__rt::AsyncCx<'s>,
            program: crate::bindings::__rt::AsyncRoot<'s, crate::bindings::__rt::Str>,
            args: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::__rt::Array<crate::bindings::__rt::Str>,
            >,
            options: crate::bindings::__rt::AsyncRoot<
                's,
                crate::bindings::sys::_ProcessOptions::Instance,
            >,
        ) -> impl ::core::future::Future<
            Output = ::core::result::Result<
                crate::bindings::__rt::AsyncRoot<'s, crate::bindings::sys::Subprocess::Instance>,
                SubprocessError<'s>,
            >,
        > + ::core::marker::Send;
    }
    pub mod ReadPipe {
        pub use ::std_common_bindings::sys::ReadPipe::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn close(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    (),
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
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
        }
    }
    pub mod WritePipe {
        pub use ::std_common_bindings::sys::WritePipe::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn close(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    (),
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
    pub mod _SubprocessState {
        pub use ::std_common_bindings::sys::_SubprocessState::*;
        #[derive(Debug)]
        pub enum WaitError {
            InvalidArgument(crate::bindings::errors::InvalidArgument::Owned),
            Io(crate::bindings::errors::Io::Owned),
            Timeout(crate::bindings::errors::Timeout::Owned),
            Panic(crate::bindings::OwnedPanic),
        }
        impl ::core::convert::From<crate::bindings::errors::InvalidArgument::Owned> for WaitError {
            fn from(err: crate::bindings::errors::InvalidArgument::Owned) -> Self {
                Self::InvalidArgument(err)
            }
        }
        impl ::core::convert::From<crate::bindings::errors::Io::Owned> for WaitError {
            fn from(err: crate::bindings::errors::Io::Owned) -> Self {
                Self::Io(err)
            }
        }
        impl ::core::convert::From<crate::bindings::errors::Timeout::Owned> for WaitError {
            fn from(err: crate::bindings::errors::Timeout::Owned) -> Self {
                Self::Timeout(err)
            }
        }
        impl ::core::convert::From<crate::bindings::OwnedPanic> for WaitError {
            fn from(panic: crate::bindings::OwnedPanic) -> Self {
                Self::Panic(panic)
            }
        }
        unsafe impl ::baml_native_rt::__glue::__IntoThrownRawVal for WaitError {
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
            fn wait(
                &self,
                timeout_nanos: ::core::option::Option<crate::bindings::__rt::BigInt>,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    crate::bindings::sys::ProcessExit::Owned,
                    WaitError,
                >,
            > + ::core::marker::Send;
            fn kill(
                &self,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<
                    (),
                    crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
                >,
            > + ::core::marker::Send;
            fn close(&self) -> impl ::core::future::Future<Output = ()> + ::core::marker::Send;
        }
    }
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
