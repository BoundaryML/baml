//! Compiler-owned registry for built-in language constructs.
//!
//! This module contains semantic metadata shared by parsing, validation, and
//! editor tooling. Human-readable documentation lives in `baml_builtins2` and
//! is keyed by the stable names exposed here.

use borsh::{BorshDeserialize, BorshSerialize};

/// The argument shape accepted by a built-in schema attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaAttributeArguments {
    None,
    String { placeholder: &'static str },
}

/// A `//rust:` directive on a rust function: how its Rust method is bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum RustDirective {
    /// `//rust:async`: the Rust method is async and may suspend the task.
    Async,
    /// `//rust:allow_object_writes`: the Rust method can create and change BAML
    /// objects, which it gets as rooted handles.
    ObjectWrites,
}

impl RustDirective {
    const fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// The set of [`RustDirective`]s written on a rust function.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct RustDirectives(u8);

impl RustDirectives {
    /// No directives.
    pub const NONE: Self = Self(0);

    /// This set with `directive` in it.
    #[must_use]
    pub const fn with(self, directive: RustDirective) -> Self {
        Self(self.0 | directive.bit())
    }

    /// Whether `directive` was written.
    pub const fn has(self, directive: RustDirective) -> bool {
        self.0 & directive.bit() != 0
    }
}

/// The kind of Rust-owned state a `rust class` keeps, one per runtime payload
/// variant. A class's kind is looked up by its path ([`Self::of_class`]); a
/// rust class with no kind of its own is [`Self::Foreign`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum RustPayloadKind {
    /// A value the VM cannot look inside, reached only through its `Arc`.
    /// Transitional: the kind of every class that has no kind of its own yet.
    Foreign,
    DefaultHasher,
    Sha256,
    Aes256GcmSiv,
    Aes128GcmSiv,
    ChaCha20Poly1305,
    XChaCha20Poly1305,
    Regex,
    CsvRecord,
    /// A `baml.sync.Semaphore`'s admission state: its slots and its queue.
    Semaphore,
    CancelToken,
    SpanId,
    TraceOptions,
    ReservedSpan,
    /// A `baml.fs.File`: a platform's open file, reached through the
    /// operations its resource trait declares.
    File,
    /// A `baml.glob.Glob`: a platform's compiled pattern.
    Glob,
    /// A `baml.net.TcpStream`: a platform's open connection.
    TcpStream,
    /// A `baml.net.TcpListener`: a platform's bound listener.
    TcpListener,
    /// A `baml.net.UdpSocket`: a platform's bound socket.
    UdpSocket,
    /// A `baml.random.Xoshiro256PlusPlus`'s generator state.
    Xoshiro256PlusPlus,
    /// A `baml.random.ChaCha20`'s generator state.
    ChaCha20,
    /// A `reflect.interface.Implementation`'s witness, being built.
    InterfaceWitness,
    /// A `baml.csv.Reader`'s state: its options, input and position.
    CsvReader,
    /// A `baml.csv.Writer`'s state: its options, counts and buffer.
    CsvWriter,
    /// A `reflect.class.Builder`'s state: the class it is defining.
    ClassBuilder,
    /// A `baml.sys.Process`'s child: a platform's running process.
    ChildProcess,
    /// A `baml.sys.ReadPipe`: a platform's pipe to read from.
    ReadPipe,
    /// A `baml.sys.WritePipe`: a platform's pipe to write to.
    WritePipe,
    /// A `baml.ws.WebSocket`: a platform's connected socket.
    WebSocket,
    /// A `baml.http.Response`'s body: a platform's response body.
    HttpBody,
    /// A `baml.http.SseStream`'s state: a platform's event stream.
    SseStream,
    /// A `baml.http.Server`'s state: its bound listener.
    HttpServer,
    /// A `baml.http.TlsConfig`'s certificate chain and private key.
    TlsKeys,
    /// A `baml.host.Value`: a host's own value, held by its reference.
    HostValue,
    /// An `ai.Prompt`: a rendered, provider-neutral prompt.
    Prompt,
    /// An `ai.OutputFormat`: an output type's schema, ready to render.
    OutputFormat,
    /// A `baml.fs.Lock`: a platform's held advisory lock.
    Lock,
    /// A `baml.sync.Permit`: one slot of a semaphore, held or queued for.
    Permit,
    /// A `baml.sync.Ticket`: a task's place in line for the keys a
    /// `baml.sync.atomic` block waits on.
    Ticket,
}

impl RustPayloadKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 39] = [
        Self::Foreign,
        Self::DefaultHasher,
        Self::Sha256,
        Self::Aes256GcmSiv,
        Self::Aes128GcmSiv,
        Self::ChaCha20Poly1305,
        Self::XChaCha20Poly1305,
        Self::Regex,
        Self::CsvRecord,
        Self::Semaphore,
        Self::CancelToken,
        Self::SpanId,
        Self::TraceOptions,
        Self::ReservedSpan,
        Self::File,
        Self::Glob,
        Self::TcpStream,
        Self::TcpListener,
        Self::UdpSocket,
        Self::Xoshiro256PlusPlus,
        Self::ChaCha20,
        Self::InterfaceWitness,
        Self::CsvReader,
        Self::CsvWriter,
        Self::ClassBuilder,
        Self::ChildProcess,
        Self::ReadPipe,
        Self::WritePipe,
        Self::WebSocket,
        Self::HttpBody,
        Self::SseStream,
        Self::HttpServer,
        Self::TlsKeys,
        Self::HostValue,
        Self::Prompt,
        Self::OutputFormat,
        Self::Lock,
        Self::Permit,
        Self::Ticket,
    ];

    /// The name of the kind's payload type and runtime variant, or `None` for
    /// [`Self::Foreign`].
    pub fn spelling(self) -> Option<&'static str> {
        match self {
            Self::Foreign => None,
            Self::DefaultHasher => Some("DefaultHasher"),
            Self::Sha256 => Some("Sha256"),
            Self::Aes256GcmSiv => Some("Aes256GcmSiv"),
            Self::Aes128GcmSiv => Some("Aes128GcmSiv"),
            Self::ChaCha20Poly1305 => Some("ChaCha20Poly1305"),
            Self::XChaCha20Poly1305 => Some("XChaCha20Poly1305"),
            Self::Regex => Some("Regex"),
            Self::CsvRecord => Some("CsvRecord"),
            Self::Semaphore => Some("Semaphore"),
            Self::CancelToken => Some("CancelToken"),
            Self::SpanId => Some("SpanId"),
            Self::TraceOptions => Some("TraceOptions"),
            Self::ReservedSpan => Some("ReservedSpan"),
            Self::File => Some("File"),
            Self::Glob => Some("Glob"),
            Self::TcpStream => Some("TcpStream"),
            Self::TcpListener => Some("TcpListener"),
            Self::UdpSocket => Some("UdpSocket"),
            Self::Xoshiro256PlusPlus => Some("Xoshiro256PlusPlus"),
            Self::ChaCha20 => Some("ChaCha20"),
            Self::InterfaceWitness => Some("InterfaceWitness"),
            Self::CsvReader => Some("CsvReader"),
            Self::CsvWriter => Some("CsvWriter"),
            Self::ClassBuilder => Some("ClassBuilder"),
            Self::ChildProcess => Some("ChildProcess"),
            Self::ReadPipe => Some("ReadPipe"),
            Self::WritePipe => Some("WritePipe"),
            Self::WebSocket => Some("WebSocket"),
            Self::HttpBody => Some("HttpBody"),
            Self::SseStream => Some("SseStream"),
            Self::HttpServer => Some("HttpServer"),
            Self::TlsKeys => Some("TlsKeys"),
            Self::HostValue => Some("HostValue"),
            Self::Prompt => Some("Prompt"),
            Self::OutputFormat => Some("OutputFormat"),
            Self::Lock => Some("Lock"),
            Self::Permit => Some("Permit"),
            Self::Ticket => Some("Ticket"),
        }
    }

    /// The path of the standard-library `rust class` whose state is of this
    /// kind, or `None` for [`Self::Foreign`], which many classes share.
    pub fn class_path(self) -> Option<&'static str> {
        match self {
            Self::Foreign => None,
            Self::DefaultHasher => Some("baml.hash.DefaultHasher"),
            Self::Sha256 => Some("baml.crypto.Sha256"),
            Self::Aes256GcmSiv => Some("baml.crypto.Aes256GcmSiv"),
            Self::Aes128GcmSiv => Some("baml.crypto.Aes128GcmSiv"),
            Self::ChaCha20Poly1305 => Some("baml.crypto.ChaCha20Poly1305"),
            Self::XChaCha20Poly1305 => Some("baml.crypto.XChaCha20Poly1305"),
            Self::Regex => Some("baml.regex.Regex"),
            Self::CsvRecord => Some("baml.csv.Record"),
            Self::Semaphore => Some("baml.sync.Semaphore"),
            Self::CancelToken => Some("baml.spawn.CancelToken"),
            Self::SpanId => Some("trace.SpanId"),
            Self::TraceOptions => Some("trace.Options"),
            Self::ReservedSpan => Some("trace.ReservedSpan"),
            Self::File => Some("baml.fs.File"),
            Self::Glob => Some("baml.glob.Glob"),
            Self::TcpStream => Some("baml.net.TcpStream"),
            Self::TcpListener => Some("baml.net.TcpListener"),
            Self::UdpSocket => Some("baml.net.UdpSocket"),
            Self::Xoshiro256PlusPlus => Some("baml.random.Xoshiro256PlusPlus"),
            Self::ChaCha20 => Some("baml.random.ChaCha20"),
            Self::InterfaceWitness => Some("reflect.interface.Implementation"),
            Self::CsvReader => Some("baml.csv._ReaderState"),
            Self::CsvWriter => Some("baml.csv._WriterState"),
            Self::ClassBuilder => Some("reflect.class._BuilderState"),
            Self::ChildProcess => Some("baml.sys._SubprocessState"),
            Self::ReadPipe => Some("baml.sys.ReadPipe"),
            Self::WritePipe => Some("baml.sys.WritePipe"),
            Self::WebSocket => Some("baml.ws.WebSocket"),
            Self::HttpBody => Some("baml.http._ResponseBody"),
            Self::SseStream => Some("baml.http._SseState"),
            Self::HttpServer => Some("baml.http._ServerState"),
            Self::TlsKeys => Some("baml.http._TlsKeys"),
            Self::HostValue => Some("baml.host.Value"),
            Self::Prompt => Some("ai.Prompt"),
            Self::OutputFormat => Some("ai.OutputFormat"),
            Self::Lock => Some("baml.fs.Lock"),
            Self::Permit => Some("baml.sync.Permit"),
            Self::Ticket => Some("baml.sync.Ticket"),
        }
    }

    /// The kind of the `rust class` at `path` (`baml.regex.Regex`):
    /// [`Self::Foreign`] for a class with no kind of its own.
    pub fn of_class(path: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.class_path() == Some(path))
            .unwrap_or(Self::Foreign)
    }
}

/// Where a schema attribute is written. Attributes belong to declarations: a
/// member position takes `@name` trailing the member, a block position takes
/// `@@name` inside the declaration's body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributePosition {
    /// `@name` trailing a class field.
    ClassField,
    /// `@name` trailing an interface field.
    InterfaceField,
    /// `@name` trailing an enum variant.
    EnumVariant,
    /// `@@name` inside a class body.
    Class,
    /// `@@name` inside an enum body.
    Enum,
    /// `@@name` inside an interface body.
    Interface,
    /// `@@name` on a function, method, or interface method signature.
    Function,
}

impl AttributePosition {
    /// The prefix an attribute is written with at this position.
    pub const fn sigil(self) -> &'static str {
        match self {
            Self::ClassField | Self::InterfaceField | Self::EnumVariant => "@",
            Self::Class | Self::Enum | Self::Interface | Self::Function => "@@",
        }
    }

    /// The position as a diagnostic reads it, article included.
    pub const fn describe(self) -> &'static str {
        match self {
            Self::ClassField => "a class field",
            Self::InterfaceField => "an interface field",
            Self::EnumVariant => "an enum variant",
            Self::Class => "a class",
            Self::Enum => "an enum",
            Self::Interface => "an interface",
            Self::Function => "a function",
        }
    }
}

/// Semantic metadata for a built-in schema attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaAttributeSpec {
    pub name: &'static str,
    pub arguments: SchemaAttributeArguments,
    pub repeatable: bool,
    /// The positions the attribute has meaning at. Anywhere else it is an
    /// error: an attribute the compiler knows but does not read at a position
    /// would otherwise be accepted and silently ignored.
    pub positions: &'static [AttributePosition],
}

impl SchemaAttributeSpec {
    /// Render the attribute without its contextual `@`/`@@` prefix.
    pub fn signature(self) -> String {
        match self.arguments {
            SchemaAttributeArguments::None => self.name.to_string(),
            SchemaAttributeArguments::String { placeholder } => {
                format!(r#"{}("{placeholder}")"#, self.name)
            }
        }
    }

    pub fn allows(self, position: AttributePosition) -> bool {
        self.positions.contains(&position)
    }
}

// No schema attribute has meaning on an interface or its fields (a contract,
// not a concrete data type: nothing is ever parsed or rendered *as* one) or on
// a function. Those positions exist so that writing one there is an error
// rather than an accepted no-op.
const DATA_MEMBERS_AND_BLOCKS: &[AttributePosition] = &[
    AttributePosition::ClassField,
    AttributePosition::EnumVariant,
    AttributePosition::Class,
    AttributePosition::Enum,
];

const DATA_MEMBERS: &[AttributePosition] = &[
    AttributePosition::ClassField,
    AttributePosition::EnumVariant,
];

pub const SCHEMA_ATTRIBUTE_SPECS: &[SchemaAttributeSpec] = &[
    SchemaAttributeSpec {
        name: "description",
        arguments: SchemaAttributeArguments::String {
            placeholder: "text",
        },
        repeatable: false,
        positions: DATA_MEMBERS_AND_BLOCKS,
    },
    SchemaAttributeSpec {
        name: "alias",
        arguments: SchemaAttributeArguments::String {
            placeholder: "name",
        },
        repeatable: false,
        positions: DATA_MEMBERS_AND_BLOCKS,
    },
    SchemaAttributeSpec {
        name: "skip",
        arguments: SchemaAttributeArguments::None,
        repeatable: false,
        positions: DATA_MEMBERS,
    },
    // BEP-075: the streaming attributes are declaration attributes. A field's
    // `@stream.done` holds the field at its default until its value is
    // complete; a class's `@@stream.done` holds the whole object.
    SchemaAttributeSpec {
        name: "stream.done",
        arguments: SchemaAttributeArguments::None,
        repeatable: false,
        positions: &[AttributePosition::ClassField, AttributePosition::Class],
    },
    // The field has no default, so its class has no partial parse until the
    // field is present.
    SchemaAttributeSpec {
        name: "stream.must_exist",
        arguments: SchemaAttributeArguments::None,
        repeatable: false,
        positions: &[AttributePosition::ClassField],
    },
    // The JSON key of a field or variant, in `baml.json` and generated SDK
    // serialization. `@alias` stays the name a model is shown.
    SchemaAttributeSpec {
        name: "json.rename",
        arguments: SchemaAttributeArguments::String { placeholder: "key" },
        repeatable: false,
        positions: DATA_MEMBERS,
    },
    // A `map<string, json>` field that holds every key no other field took,
    // and writes them next to the other fields.
    SchemaAttributeSpec {
        name: "json.flatten",
        arguments: SchemaAttributeArguments::None,
        repeatable: false,
        positions: &[AttributePosition::ClassField],
    },
    // A `map<string, json>` field that makes its class the member of a union
    // that takes any object no other member's literals match. It holds the
    // whole object, and is all the class writes.
    SchemaAttributeSpec {
        name: "json.fallback",
        arguments: SchemaAttributeArguments::None,
        repeatable: false,
        positions: &[AttributePosition::ClassField],
    },
    // The class's optional fields holding `null` are left out when it is
    // written. A `json` field keeps its `null`, which is a value there.
    SchemaAttributeSpec {
        name: "json.omit_nulls",
        arguments: SchemaAttributeArguments::None,
        repeatable: false,
        positions: &[AttributePosition::Class],
    },
    // Telemetry records a redaction marker in place of the value: a field's
    // `@trace.redact` withholds that field, a class's `@@trace.redact` every
    // instance of the class whole.
    SchemaAttributeSpec {
        name: "trace.redact",
        arguments: SchemaAttributeArguments::None,
        repeatable: false,
        positions: &[AttributePosition::ClassField, AttributePosition::Class],
    },
];

pub fn schema_attribute_spec(name: &str) -> Option<&'static SchemaAttributeSpec> {
    SCHEMA_ATTRIBUTE_SPECS.iter().find(|spec| spec.name == name)
}

/// The schema attributes that have meaning at `position`, in table order.
pub fn schema_attribute_specs_at(
    position: AttributePosition,
) -> impl Iterator<Item = &'static SchemaAttributeSpec> {
    SCHEMA_ATTRIBUTE_SPECS
        .iter()
        .filter(move |spec| spec.allows(position))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_payload_kinds_round_trip_through_their_class_paths() {
        for kind in RustPayloadKind::ALL {
            match kind.class_path() {
                Some(path) => assert_eq!(RustPayloadKind::of_class(path), kind),
                None => assert_eq!(kind, RustPayloadKind::Foreign),
            }
        }
        assert_eq!(
            RustPayloadKind::of_class("baml.sap._ParseCache"),
            RustPayloadKind::Foreign
        );
    }

    /// Lock the Borsh wire format: compiled artifacts store a kind by its tag,
    /// so every kind keeps its tag and a new kind takes the next one.
    #[test]
    fn rust_payload_kind_borsh_tags_are_locked() {
        fn locked(kind: RustPayloadKind) -> u8 {
            match kind {
                RustPayloadKind::Foreign => 0,
                RustPayloadKind::DefaultHasher => 1,
                RustPayloadKind::Sha256 => 2,
                RustPayloadKind::Aes256GcmSiv => 3,
                RustPayloadKind::Aes128GcmSiv => 4,
                RustPayloadKind::ChaCha20Poly1305 => 5,
                RustPayloadKind::XChaCha20Poly1305 => 6,
                RustPayloadKind::Regex => 7,
                RustPayloadKind::CsvRecord => 8,
                RustPayloadKind::Semaphore => 9,
                RustPayloadKind::CancelToken => 10,
                RustPayloadKind::SpanId => 11,
                RustPayloadKind::TraceOptions => 12,
                RustPayloadKind::ReservedSpan => 13,
                RustPayloadKind::File => 14,
                RustPayloadKind::Glob => 15,
                RustPayloadKind::TcpStream => 16,
                RustPayloadKind::TcpListener => 17,
                RustPayloadKind::UdpSocket => 18,
                RustPayloadKind::Xoshiro256PlusPlus => 19,
                RustPayloadKind::ChaCha20 => 20,
                RustPayloadKind::InterfaceWitness => 21,
                RustPayloadKind::CsvReader => 22,
                RustPayloadKind::CsvWriter => 23,
                RustPayloadKind::ClassBuilder => 24,
                RustPayloadKind::ChildProcess => 25,
                RustPayloadKind::ReadPipe => 26,
                RustPayloadKind::WritePipe => 27,
                RustPayloadKind::WebSocket => 28,
                RustPayloadKind::HttpBody => 29,
                RustPayloadKind::SseStream => 30,
                RustPayloadKind::HttpServer => 31,
                RustPayloadKind::TlsKeys => 32,
                RustPayloadKind::HostValue => 33,
                RustPayloadKind::Prompt => 34,
                RustPayloadKind::OutputFormat => 35,
                RustPayloadKind::Lock => 36,
                RustPayloadKind::Permit => 37,
                RustPayloadKind::Ticket => 38,
            }
        }
        for (index, kind) in RustPayloadKind::ALL.into_iter().enumerate() {
            assert_eq!(borsh::to_vec(&kind).unwrap(), [locked(kind)], "{kind:?}");
            assert_eq!(
                usize::from(locked(kind)),
                index,
                "{kind:?} is out of order in `ALL`"
            );
        }
    }

    #[test]
    fn schema_attribute_lookup_and_signatures() {
        assert_eq!(
            schema_attribute_spec("alias").map(|spec| spec.signature()),
            Some(r#"alias("name")"#.to_string())
        );
        assert_eq!(
            schema_attribute_spec("skip").map(|spec| spec.signature()),
            Some("skip".to_string())
        );
        assert_eq!(
            schema_attribute_spec("stream.done").map(|spec| spec.signature()),
            Some("stream.done".to_string())
        );
        assert!(schema_attribute_spec("stream.with_state").is_none());
    }

    #[test]
    fn schema_attribute_positions() {
        let names_at = |position| {
            schema_attribute_specs_at(position)
                .map(|spec| spec.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names_at(AttributePosition::ClassField),
            [
                "description",
                "alias",
                "skip",
                "stream.done",
                "stream.must_exist",
                "json.rename",
                "json.flatten",
                "json.fallback",
                "trace.redact"
            ]
        );
        assert_eq!(
            names_at(AttributePosition::EnumVariant),
            ["description", "alias", "skip", "json.rename"]
        );
        assert_eq!(
            names_at(AttributePosition::Class),
            [
                "description",
                "alias",
                "stream.done",
                "json.omit_nulls",
                "trace.redact"
            ]
        );
        assert_eq!(names_at(AttributePosition::Enum), ["description", "alias"]);
        assert!(names_at(AttributePosition::Interface).is_empty());
        assert!(names_at(AttributePosition::Function).is_empty());
        assert!(names_at(AttributePosition::InterfaceField).is_empty());
    }
}
