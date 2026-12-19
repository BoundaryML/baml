use std::sync::Arc;

use baml_base::RustPayloadKind;

use crate::{BexRustData, HeapPtr};

#[derive(Clone, Debug)]
pub struct RustInstance {
    pub class: HeapPtr,
    pub class_type_args: thin_vec::ThinVec<crate::RealizedTy>,
    pub payload: RustPayload,
    pub cleaned: crate::CleanupLatch,
}

pub mod payload {
    use std::sync::Arc;

    use crate::OwnedState;

    pub type DefaultHasher = Box<OwnedState<std::hash::DefaultHasher>>;
    pub type Sha256 = Box<OwnedState<sha2::Sha256>>;
    pub type Aes256GcmSiv = Arc<aes_gcm_siv::Aes256GcmSiv>;
    pub type Aes128GcmSiv = Arc<aes_gcm_siv::Aes128GcmSiv>;
    pub type ChaCha20Poly1305 = Arc<chacha20poly1305::ChaCha20Poly1305>;
    pub type XChaCha20Poly1305 = Arc<chacha20poly1305::XChaCha20Poly1305>;
    pub type Regex = Arc<sys_regex::Program>;
    pub type CsvRecord = Arc<crate::CsvRecord>;
    pub type Semaphore = Arc<crate::LimitInner>;
    pub type CancelToken = Arc<crate::cancellation::CancelTokenState>;
    pub type SpanId = Box<crate::trace::SpanId>;
    pub type TraceOptions = Arc<crate::trace::TraceOptionsData>;
    pub type ReservedSpan = Arc<crate::trace::ReservedSpanData>;
    pub type File = Arc<dyn crate::resource::FileResource>;
    pub type Glob = Arc<dyn crate::resource::GlobResource>;
    pub type TcpStream = Arc<dyn crate::resource::TcpStreamResource>;
    pub type TcpListener = Arc<dyn crate::resource::TcpListenerResource>;
    pub type UdpSocket = Arc<dyn crate::resource::UdpSocketResource>;
    pub type Xoshiro256PlusPlus = Box<OwnedState<rand_xoshiro::Xoshiro256PlusPlus>>;
    pub type ChaCha20 = Box<OwnedState<rand_chacha::ChaCha20Rng>>;
    pub type InterfaceWitness = Box<crate::InterfaceWitness>;
    pub type CsvReader = Arc<crate::MeteredMutex<crate::csv::ReaderState>>;
    pub type CsvWriter = Arc<crate::MeteredMutex<crate::csv::WriterState>>;
    pub type ClassBuilder = Arc<crate::MeteredMutex<crate::class_builder::BuilderState>>;
    pub type ChildProcess = Arc<dyn crate::resource::ChildProcessResource>;
    pub type ReadPipe = Arc<dyn crate::resource::ReadPipeResource>;
    pub type WritePipe = Arc<dyn crate::resource::WritePipeResource>;
    pub type WebSocket = Arc<dyn crate::resource::WebSocketResource>;
    pub type HttpBody = Arc<dyn crate::resource::HttpBodyResource>;
    pub type SseStream = Arc<dyn crate::resource::SseStreamResource>;
    pub type HttpServer = Arc<crate::http::ServerState>;
    pub type TlsKeys = Arc<crate::http::TlsKeys>;
    pub type HostValue = Arc<bex_resource_types::HostValueArc>;
    pub type Prompt = Arc<crate::PromptAst>;
    pub type OutputFormat = Arc<dyn crate::resource::OutputFormatResource>;
    pub type Lock = Arc<dyn crate::resource::LockResource>;
    pub type Permit = Arc<crate::PermitState>;
    pub type Ticket = Arc<crate::Waiter>;
}

#[derive(Clone)]
pub enum RustPayload {
    Foreign(Arc<dyn BexRustData>),
    DefaultHasher(payload::DefaultHasher),
    Sha256(payload::Sha256),
    Aes256GcmSiv(payload::Aes256GcmSiv),
    Aes128GcmSiv(payload::Aes128GcmSiv),
    ChaCha20Poly1305(payload::ChaCha20Poly1305),
    XChaCha20Poly1305(payload::XChaCha20Poly1305),
    Regex(payload::Regex),
    CsvRecord(payload::CsvRecord),
    Semaphore(payload::Semaphore),
    CancelToken(payload::CancelToken),
    SpanId(payload::SpanId),
    TraceOptions(payload::TraceOptions),
    ReservedSpan(payload::ReservedSpan),
    File(payload::File),
    Glob(payload::Glob),
    TcpStream(payload::TcpStream),
    TcpListener(payload::TcpListener),
    UdpSocket(payload::UdpSocket),
    Xoshiro256PlusPlus(payload::Xoshiro256PlusPlus),
    ChaCha20(payload::ChaCha20),
    InterfaceWitness(payload::InterfaceWitness),
    CsvReader(payload::CsvReader),
    CsvWriter(payload::CsvWriter),
    ClassBuilder(payload::ClassBuilder),
    ChildProcess(payload::ChildProcess),
    ReadPipe(payload::ReadPipe),
    WritePipe(payload::WritePipe),
    WebSocket(payload::WebSocket),
    HttpBody(payload::HttpBody),
    SseStream(payload::SseStream),
    HttpServer(payload::HttpServer),
    TlsKeys(payload::TlsKeys),
    HostValue(payload::HostValue),
    Prompt(payload::Prompt),
    OutputFormat(payload::OutputFormat),
    Lock(payload::Lock),
    Permit(payload::Permit),
    Ticket(payload::Ticket),
}

impl RustPayload {
    pub fn kind(&self) -> RustPayloadKind {
        match self {
            Self::Foreign(_) => RustPayloadKind::Foreign,
            Self::DefaultHasher(_) => RustPayloadKind::DefaultHasher,
            Self::Sha256(_) => RustPayloadKind::Sha256,
            Self::Aes256GcmSiv(_) => RustPayloadKind::Aes256GcmSiv,
            Self::Aes128GcmSiv(_) => RustPayloadKind::Aes128GcmSiv,
            Self::ChaCha20Poly1305(_) => RustPayloadKind::ChaCha20Poly1305,
            Self::XChaCha20Poly1305(_) => RustPayloadKind::XChaCha20Poly1305,
            Self::Regex(_) => RustPayloadKind::Regex,
            Self::CsvRecord(_) => RustPayloadKind::CsvRecord,
            Self::Semaphore(_) => RustPayloadKind::Semaphore,
            Self::CancelToken(_) => RustPayloadKind::CancelToken,
            Self::SpanId(_) => RustPayloadKind::SpanId,
            Self::TraceOptions(_) => RustPayloadKind::TraceOptions,
            Self::ReservedSpan(_) => RustPayloadKind::ReservedSpan,
            Self::File(_) => RustPayloadKind::File,
            Self::Glob(_) => RustPayloadKind::Glob,
            Self::TcpStream(_) => RustPayloadKind::TcpStream,
            Self::TcpListener(_) => RustPayloadKind::TcpListener,
            Self::UdpSocket(_) => RustPayloadKind::UdpSocket,
            Self::Xoshiro256PlusPlus(_) => RustPayloadKind::Xoshiro256PlusPlus,
            Self::ChaCha20(_) => RustPayloadKind::ChaCha20,
            Self::InterfaceWitness(_) => RustPayloadKind::InterfaceWitness,
            Self::CsvReader(_) => RustPayloadKind::CsvReader,
            Self::CsvWriter(_) => RustPayloadKind::CsvWriter,
            Self::ClassBuilder(_) => RustPayloadKind::ClassBuilder,
            Self::ChildProcess(_) => RustPayloadKind::ChildProcess,
            Self::ReadPipe(_) => RustPayloadKind::ReadPipe,
            Self::WritePipe(_) => RustPayloadKind::WritePipe,
            Self::WebSocket(_) => RustPayloadKind::WebSocket,
            Self::HttpBody(_) => RustPayloadKind::HttpBody,
            Self::SseStream(_) => RustPayloadKind::SseStream,
            Self::HttpServer(_) => RustPayloadKind::HttpServer,
            Self::TlsKeys(_) => RustPayloadKind::TlsKeys,
            Self::HostValue(_) => RustPayloadKind::HostValue,
            Self::Prompt(_) => RustPayloadKind::Prompt,
            Self::OutputFormat(_) => RustPayloadKind::OutputFormat,
            Self::Lock(_) => RustPayloadKind::Lock,
            Self::Permit(_) => RustPayloadKind::Permit,
            Self::Ticket(_) => RustPayloadKind::Ticket,
        }
    }

    pub fn network(&self) -> Option<&crate::network::NetworkContext> {
        match self {
            Self::File(resource) => resource.network(),
            Self::Glob(resource) => resource.network(),
            Self::TcpStream(resource) => resource.network(),
            Self::TcpListener(resource) => resource.network(),
            Self::UdpSocket(resource) => resource.network(),
            Self::ChildProcess(resource) => resource.network(),
            Self::ReadPipe(resource) => resource.network(),
            Self::WritePipe(resource) => resource.network(),
            Self::WebSocket(resource) => resource.network(),
            Self::HttpBody(resource) => resource.network(),
            Self::SseStream(resource) => resource.network(),
            Self::OutputFormat(resource) => resource.network(),
            Self::Lock(resource) => resource.network(),
            Self::Foreign(_)
            | Self::DefaultHasher(_)
            | Self::Sha256(_)
            | Self::Aes256GcmSiv(_)
            | Self::Aes128GcmSiv(_)
            | Self::ChaCha20Poly1305(_)
            | Self::XChaCha20Poly1305(_)
            | Self::Regex(_)
            | Self::CsvRecord(_)
            | Self::Semaphore(_)
            | Self::Permit(_)
            | Self::Ticket(_)
            | Self::CancelToken(_)
            | Self::SpanId(_)
            | Self::TraceOptions(_)
            | Self::ReservedSpan(_)
            | Self::Xoshiro256PlusPlus(_)
            | Self::ChaCha20(_)
            | Self::InterfaceWitness(_)
            | Self::CsvReader(_)
            | Self::CsvWriter(_)
            | Self::ClassBuilder(_)
            | Self::HttpServer(_)
            | Self::TlsKeys(_)
            | Self::HostValue(_)
            | Self::Prompt(_) => None,
        }
    }
}

impl RustPayload {
    pub fn payload_type_id(&self) -> std::any::TypeId {
        use std::any::TypeId;
        match self {
            Self::Foreign(data) => crate::RustDataArc::payload_type_id(data),
            Self::DefaultHasher(_) => TypeId::of::<payload::DefaultHasher>(),
            Self::Sha256(_) => TypeId::of::<payload::Sha256>(),
            Self::Aes256GcmSiv(_) => TypeId::of::<payload::Aes256GcmSiv>(),
            Self::Aes128GcmSiv(_) => TypeId::of::<payload::Aes128GcmSiv>(),
            Self::ChaCha20Poly1305(_) => TypeId::of::<payload::ChaCha20Poly1305>(),
            Self::XChaCha20Poly1305(_) => TypeId::of::<payload::XChaCha20Poly1305>(),
            Self::Regex(_) => TypeId::of::<payload::Regex>(),
            Self::CsvRecord(_) => TypeId::of::<payload::CsvRecord>(),
            Self::Semaphore(_) => TypeId::of::<payload::Semaphore>(),
            Self::CancelToken(_) => TypeId::of::<payload::CancelToken>(),
            Self::SpanId(_) => TypeId::of::<payload::SpanId>(),
            Self::TraceOptions(_) => TypeId::of::<payload::TraceOptions>(),
            Self::ReservedSpan(_) => TypeId::of::<payload::ReservedSpan>(),
            Self::File(_) => TypeId::of::<payload::File>(),
            Self::Glob(_) => TypeId::of::<payload::Glob>(),
            Self::TcpStream(_) => TypeId::of::<payload::TcpStream>(),
            Self::TcpListener(_) => TypeId::of::<payload::TcpListener>(),
            Self::UdpSocket(_) => TypeId::of::<payload::UdpSocket>(),
            Self::Xoshiro256PlusPlus(_) => TypeId::of::<payload::Xoshiro256PlusPlus>(),
            Self::ChaCha20(_) => TypeId::of::<payload::ChaCha20>(),
            Self::InterfaceWitness(_) => TypeId::of::<payload::InterfaceWitness>(),
            Self::CsvReader(_) => TypeId::of::<payload::CsvReader>(),
            Self::CsvWriter(_) => TypeId::of::<payload::CsvWriter>(),
            Self::ClassBuilder(_) => TypeId::of::<payload::ClassBuilder>(),
            Self::ChildProcess(_) => TypeId::of::<payload::ChildProcess>(),
            Self::ReadPipe(_) => TypeId::of::<payload::ReadPipe>(),
            Self::WritePipe(_) => TypeId::of::<payload::WritePipe>(),
            Self::WebSocket(_) => TypeId::of::<payload::WebSocket>(),
            Self::HttpBody(_) => TypeId::of::<payload::HttpBody>(),
            Self::SseStream(_) => TypeId::of::<payload::SseStream>(),
            Self::HttpServer(_) => TypeId::of::<payload::HttpServer>(),
            Self::TlsKeys(_) => TypeId::of::<payload::TlsKeys>(),
            Self::HostValue(_) => TypeId::of::<payload::HostValue>(),
            Self::Prompt(_) => TypeId::of::<payload::Prompt>(),
            Self::OutputFormat(_) => TypeId::of::<payload::OutputFormat>(),
            Self::Lock(_) => TypeId::of::<payload::Lock>(),
            Self::Permit(_) => TypeId::of::<payload::Permit>(),
            Self::Ticket(_) => TypeId::of::<payload::Ticket>(),
        }
    }
}

impl std::fmt::Debug for RustPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RustPayload").field(&self.kind()).finish()
    }
}

impl RustInstance {
    pub fn new(
        class: HeapPtr,
        class_type_args: thin_vec::ThinVec<crate::RealizedTy>,
        payload: RustPayload,
    ) -> Self {
        Self {
            class,
            class_type_args,
            payload,
            cleaned: crate::CleanupLatch::new(false),
        }
    }
}

impl RustInstance {
    #[must_use]
    pub fn fits(&self, class: &crate::Class) -> bool {
        matches!(class.body, crate::ClassBody::RustType(kind) if kind == self.payload.kind())
            && self.class_type_args.len() == class.generic_param_count
    }
}

impl std::fmt::Display for RustInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<rust instance holding {:?}>", self.payload.kind())
    }
}
