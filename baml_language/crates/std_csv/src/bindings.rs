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
        OnError, Position, QuoteStyle, Ragged, ReaderOptions, Rows, Terminator, Trim,
        WriterOptions,
    };
    pub trait Rust {
        fn _reader<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            source: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>,
            options: ::core::option::Option<
                crate::bindings::__rt::Root<'s, crate::bindings::csv::ReaderOptions::Instance>,
            >,
            owns_file: bool,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _writer<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            file: crate::bindings::__rt::Root<'s, crate::bindings::fs::File::Instance>,
            options: ::core::option::Option<
                crate::bindings::__rt::Root<'s, crate::bindings::csv::WriterOptions::Instance>,
            >,
            owns_file: bool,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _buffer<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            options: ::core::option::Option<
                crate::bindings::__rt::Root<'s, crate::bindings::csv::WriterOptions::Instance>,
            >,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _validate_columns<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            r: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
        ) -> ::core::result::Result<
            (),
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _try_decode<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            rec: crate::bindings::__rt::Root<'s, crate::bindings::csv::Record::Instance>,
            r: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _decode_record<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            rec: crate::bindings::__rt::Root<'s, crate::bindings::csv::Record::Instance>,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _cell_by_name<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            rec: crate::bindings::__rt::Root<'s, crate::bindings::csv::Record::Instance>,
            column: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
        ) -> ::core::result::Result<
            ::core::option::Option<crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _cell_by_index<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            rec: crate::bindings::__rt::Root<'s, crate::bindings::csv::Record::Instance>,
            index: i64,
        ) -> ::core::result::Result<
            ::core::option::Option<crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _encode_row<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            w: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            row: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _encode_rows<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            w: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            rows: crate::bindings::__rt::Root<
                's,
                crate::bindings::__rt::Array<crate::bindings::__rt::Any>,
            >,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
            crate::bindings::GcThrow<
                's,
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
            >,
        >;
        fn _to_markdown<'s>(
            gc: &mut crate::bindings::__rt::Gc<'s>,
            type_param_0_t: crate::bindings::__rt::Type<'s>,
            rows: crate::bindings::__rt::Root<
                's,
                crate::bindings::__rt::Array<crate::bindings::__rt::Any>,
            >,
            max_rows: i64,
        ) -> ::core::result::Result<
            crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
            crate::bindings::Panic<'s>,
        >;
    }
    pub mod Reader {
        pub use ::std_common_bindings::csv::Reader::*;
        pub trait Rust {
            fn skipped<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<
                    's,
                    crate::bindings::__rt::Array<crate::bindings::csv::Error::Instance>,
                >,
                crate::bindings::Panic<'s>,
            >;
            fn skipped_count<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<i64, crate::bindings::Panic<'s>>;
            fn position<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Position::Instance>,
                crate::bindings::Panic<'s>,
            >;
            fn _poll<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
                >,
            >;
            fn _poll_headers<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::__rt::Any>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
                >,
            >;
            fn _feed<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
                chunk: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bytes>,
            ) -> ::core::result::Result<(), crate::bindings::Panic<'s>>;
            fn _feed_eof<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<(), crate::bindings::Panic<'s>>;
            fn _mark_closed<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<(), crate::bindings::Panic<'s>>;
            fn _mark_exhausted<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Reader::Instance>,
            ) -> ::core::result::Result<(), crate::bindings::Panic<'s>>;
        }
    }
    pub mod Record {
        pub use ::std_common_bindings::csv::Record::*;
        pub trait Rust:
            ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        {
            fn fields<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<
                    's,
                    crate::bindings::__rt::Array<crate::bindings::__rt::Str>,
                >,
                crate::bindings::Panic<'s>,
            >;
            fn length<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<i64, crate::bindings::Panic<'s>>;
            fn position<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::csv::Position::Instance>,
                crate::bindings::Panic<'s>,
            >;
            fn to_map<'s>(
                &self,
                gc: &mut crate::bindings::__rt::Gc<'s>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<
                    's,
                    crate::bindings::__rt::Map<
                        crate::bindings::__rt::Str,
                        crate::bindings::__rt::Str,
                    >,
                >,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
                >,
            >;
        }
    }
    pub mod Writer {
        pub use ::std_common_bindings::csv::Writer::*;
        pub trait Rust {
            fn records_written<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            ) -> ::core::result::Result<i64, crate::bindings::Panic<'s>>;
            fn text<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
                >,
            >;
            fn _encode_record<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
                record: crate::bindings::__rt::Root<
                    's,
                    crate::bindings::__rt::Array<
                        ::core::option::Option<crate::bindings::__rt::Any>,
                    >,
                >,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
                >,
            >;
            fn _encode_header<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
                names: crate::bindings::__rt::Root<
                    's,
                    crate::bindings::__rt::Array<crate::bindings::__rt::Str>,
                >,
            ) -> ::core::result::Result<
                crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
                crate::bindings::GcThrow<
                    's,
                    crate::bindings::__rt::Root<'s, crate::bindings::csv::Error::Instance>,
                >,
            >;
            fn _bytes_written<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            ) -> ::core::result::Result<i64, crate::bindings::Panic<'s>>;
            fn _mark_closed<'s>(
                gc: &mut crate::bindings::__rt::Gc<'s>,
                this: crate::bindings::__rt::Root<'s, crate::bindings::csv::Writer::Instance>,
            ) -> ::core::result::Result<(), crate::bindings::Panic<'s>>;
        }
    }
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
    pub use ::std_common_bindings::url::{Domain, Error, ErrorKind, Ipv4, Ipv6, Origin, Url};
}
pub mod ws {
    pub use ::std_common_bindings::ws::{CloseEvent, WebSocket};
}
pub mod yaml {
    pub use ::std_common_bindings::yaml::ParseError;
}
