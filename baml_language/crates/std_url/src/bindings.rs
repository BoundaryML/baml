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
    pub use ::std_common_bindings::url::{Domain, Error, ErrorKind, Ipv4, Ipv6};
    pub trait Rust {
        fn _parse<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            input: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
            base: ::core::option::Option<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
            >,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
            >,
        >;
        fn parse_host<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            input: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
            >,
        >;
        fn from_file_path<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            path: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
            >,
        >;
        fn percent_encode(input: &str) -> ::std::string::String;
        fn percent_decode(input: &str) -> ::std::string::String;
        fn percent_decode_bytes(input: &str) -> ::std::vec::Vec<u8>;
        fn form_urlencode(
            pairs: ::std::vec::Vec<(::std::string::String, ::std::string::String)>,
        ) -> ::std::string::String;
        fn form_urldecode(
            input: &str,
        ) -> ::std::vec::Vec<(::std::string::String, ::std::string::String)>;
        fn _format_ipv6(
            s0: i64,
            s1: i64,
            s2: i64,
            s3: i64,
            s4: i64,
            s5: i64,
            s6: i64,
            s7: i64,
        ) -> ::std::string::String;
    }
    pub mod Origin {
        pub use ::std_common_bindings::url::Origin::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn is_tuple(&self) -> bool;
            fn scheme(&self) -> ::core::option::Option<::std::string::String>;
            fn host<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                ::core::option::Option<crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>>,
                crate::bindings::Panic<'s>,
            >;
            fn port(&self) -> ::core::option::Option<i64>;
            fn _to_string(&self) -> ::std::string::String;
            fn _eq<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                other: crate::bindings::__rt::Root<'s, crate::bindings::url::Origin::Instance>,
            ) -> ::core::result::Result<bool, crate::bindings::Panic<'s>>;
            fn _hash_key(&self) -> ::std::vec::Vec<u8>;
        }
    }
    pub mod Url {
        pub use ::std_common_bindings::url::Url::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn to_file_path<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
                >,
            >;
            fn scheme(&self) -> ::std::string::String;
            fn username(&self) -> ::std::string::String;
            fn password(&self) -> ::core::option::Option<::std::string::String>;
            fn host<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                ::core::option::Option<crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>>,
                crate::bindings::Panic<'s>,
            >;
            fn port(&self) -> ::core::option::Option<i64>;
            fn port_or_known_default(&self) -> ::core::option::Option<i64>;
            fn origin<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Origin::Instance>,
                crate::bindings::Panic<'s>,
            >;
            fn path(&self) -> ::std::string::String;
            fn path_segments(
                &self,
            ) -> ::core::option::Option<::std::vec::Vec<::std::string::String>>;
            fn query(&self) -> ::core::option::Option<::std::string::String>;
            fn fragment(&self) -> ::core::option::Option<::std::string::String>;
            fn cannot_be_a_base(&self) -> bool;
            fn as_str(&self) -> ::std::string::String;
            fn with_scheme<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                scheme: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
                >,
            >;
            fn with_username<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                username: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
                >,
            >;
            fn with_password<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                password: ::core::option::Option<
                    crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                >,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
                >,
            >;
            fn with_host<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                host: ::core::option::Option<
                    crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                >,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
                >,
            >;
            fn with_port<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                port: ::core::option::Option<i64>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
                >,
            >;
            fn with_path<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                path: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::url::Error::Instance>,
                >,
            >;
            fn with_query<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                query: ::core::option::Option<
                    crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                >,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::Panic<'s>,
            >;
            fn with_fragment<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
                fragment: ::core::option::Option<
                    crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                >,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::url::Url::Instance>,
                crate::bindings::Panic<'s>,
            >;
        }
    }
}
pub mod ws {
    pub use ::std_common_bindings::ws::{CloseEvent, WebSocket};
}
pub mod yaml {
    pub use ::std_common_bindings::yaml::ParseError;
}
