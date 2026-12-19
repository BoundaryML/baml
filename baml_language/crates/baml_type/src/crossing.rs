#[cfg(feature = "salsa")]
use baml_base::LangRoots;
use baml_base::{ConcreteMediaKind, LangItem, RustPayloadKind, lang_item};
use borsh::{BorshDeserialize, BorshSerialize};

#[cfg(feature = "salsa")]
use crate::DeclName;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ClassCrossing {
    Fields,
    Opaque,
    Stream,
    FunctionSpec,
    Media(ConcreteMediaKind),
    Prompt,
    HostValue,
}

impl ClassCrossing {
    #[cfg(feature = "salsa")]
    pub fn of_declaration(lang: LangRoots, head: &DeclName) -> Self {
        let is = |item: LangItem| DeclName::of_lang_item(lang, item).as_ref() == Some(head);
        if let Some(kind) = ConcreteMediaKind::ALL
            .into_iter()
            .find(|kind| is(kind.wrapper_class()))
        {
            return Self::Media(kind);
        }
        BoundaryClass::ALL
            .into_iter()
            .find(|class| is(class.item()))
            .map_or(Self::Fields, BoundaryClass::crossing)
    }

    pub const fn of_kind(kind: RustPayloadKind) -> Self {
        match kind {
            RustPayloadKind::Prompt => Self::Prompt,
            RustPayloadKind::HostValue => Self::HostValue,
            RustPayloadKind::Foreign
            | RustPayloadKind::DefaultHasher
            | RustPayloadKind::Sha256
            | RustPayloadKind::Aes256GcmSiv
            | RustPayloadKind::Aes128GcmSiv
            | RustPayloadKind::ChaCha20Poly1305
            | RustPayloadKind::XChaCha20Poly1305
            | RustPayloadKind::Regex
            | RustPayloadKind::CsvRecord
            | RustPayloadKind::Semaphore
            | RustPayloadKind::CancelToken
            | RustPayloadKind::SpanId
            | RustPayloadKind::TraceOptions
            | RustPayloadKind::ReservedSpan
            | RustPayloadKind::File
            | RustPayloadKind::Glob
            | RustPayloadKind::TcpStream
            | RustPayloadKind::TcpListener
            | RustPayloadKind::UdpSocket
            | RustPayloadKind::Xoshiro256PlusPlus
            | RustPayloadKind::ChaCha20
            | RustPayloadKind::InterfaceWitness
            | RustPayloadKind::CsvReader
            | RustPayloadKind::CsvWriter
            | RustPayloadKind::ClassBuilder
            | RustPayloadKind::ChildProcess
            | RustPayloadKind::ReadPipe
            | RustPayloadKind::WritePipe
            | RustPayloadKind::WebSocket
            | RustPayloadKind::HttpBody
            | RustPayloadKind::SseStream
            | RustPayloadKind::HttpServer
            | RustPayloadKind::TlsKeys
            | RustPayloadKind::OutputFormat
            | RustPayloadKind::Lock
            | RustPayloadKind::Permit
            | RustPayloadKind::Ticket => Self::Opaque,
        }
    }

    #[must_use]
    pub const fn runtime_owned(self) -> bool {
        match self {
            Self::Opaque | Self::Prompt | Self::HostValue => true,
            Self::Fields | Self::Stream | Self::FunctionSpec | Self::Media(_) => false,
        }
    }

    pub const fn host_builds(self) -> bool {
        match self {
            Self::Fields => true,
            Self::Opaque
            | Self::Stream
            | Self::FunctionSpec
            | Self::Media(_)
            | Self::Prompt
            | Self::HostValue => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoundaryClass {
    Stream,
    FunctionSpec,
    Package,
}

impl BoundaryClass {
    pub const ALL: [Self; 3] = [Self::Stream, Self::FunctionSpec, Self::Package];

    pub const fn item(self) -> LangItem {
        match self {
            Self::Stream => lang_item!(Ai: stream.Stream),
            Self::FunctionSpec => lang_item!(Ai: FunctionSpec),
            Self::Package => lang_item!(Reflect: Package),
        }
    }

    pub const fn crossing(self) -> ClassCrossing {
        match self {
            Self::Stream => ClassCrossing::Stream,
            Self::FunctionSpec => ClassCrossing::FunctionSpec,
            Self::Package => ClassCrossing::Opaque,
        }
    }
}
