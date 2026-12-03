//! Instances of rust classes.
//!
//! A rust class keeps its state in Rust rather than in BAML fields. Its
//! instance is one heap object: the class it belongs to, the type arguments
//! it was built at, and the state itself, which no BAML code can name, read,
//! or reassign. That is what keeps the state tied to exactly one class at
//! exactly its type arguments: nothing can move an `OrderedSet<int>`'s
//! members under an `OrderedSet<string>`, because there is no field to move.
//!
//! The state is a Rust value of any type that implements [`BexRustData`],
//! held in an `Arc`. Everything a heap value does that depends on the state
//! (measuring it, copying it, reporting its traced request) is a method of
//! that trait, so the runtime never needs to know the type. A native names
//! the type it expects and downcasts, which fails loudly on a mismatch.

use std::sync::Arc;

use crate::{BexRustData, HeapPtr, RustDataArc};

/// How a state type is held in a [`RustPayload`]: a shared `Arc` of a
/// [`BexRustData`] is the payload itself, and a resource the platform
/// implements is wrapped in its generated state type.
pub trait PayloadState: Sized {
    /// What the state is a handle to, borrowed from the payload.
    type Target: ?Sized;
    /// A payload holding this state.
    fn into_payload(self) -> RustPayload;
    /// The state `payload` holds, if it is of this type: a new handle to it.
    fn from_payload(payload: &RustPayload) -> Option<Self>;
    /// The state `payload` holds, if it is of this type, borrowed.
    fn state(payload: &RustPayload) -> Option<&Self::Target>;
}

impl<T: BexRustData> PayloadState for Arc<T> {
    type Target = T;

    fn into_payload(self) -> RustPayload {
        RustPayload::Data(self)
    }

    fn from_payload(payload: &RustPayload) -> Option<Self> {
        payload.share::<T>()
    }

    fn state(payload: &RustPayload) -> Option<&T> {
        payload.downcast_ref::<T>()
    }
}

/// The state of a class whose state type is above this crate, which its
/// natives downcast.
impl PayloadState for Arc<dyn BexRustData> {
    type Target = dyn BexRustData;

    fn into_payload(self) -> RustPayload {
        RustPayload::Data(self)
    }

    fn from_payload(payload: &RustPayload) -> Option<Self> {
        match payload {
            RustPayload::Data(data) => Some(Arc::clone(data)),
            RustPayload::InterfaceWitness(_) => None,
        }
    }

    fn state(payload: &RustPayload) -> Option<&(dyn BexRustData + 'static)> {
        match payload {
            RustPayload::Data(data) => Some(&**data),
            RustPayload::InterfaceWitness(_) => None,
        }
    }
}

impl PayloadState for Box<crate::InterfaceWitness> {
    type Target = crate::InterfaceWitness;

    fn into_payload(self) -> RustPayload {
        RustPayload::InterfaceWitness(self)
    }

    fn from_payload(payload: &RustPayload) -> Option<Self> {
        Self::state(payload).map(|witness| Box::new(witness.clone()))
    }

    fn state(payload: &RustPayload) -> Option<&crate::InterfaceWitness> {
        match payload {
            RustPayload::InterfaceWitness(witness) => Some(witness),
            RustPayload::Data(_) => None,
        }
    }
}

/// The instance of a rust class.
///
/// The class and type arguments are what a field-backed instance's cell
/// holds (see [`InstanceRef`](crate::InstanceRef)); the payload stands in for
/// the fields a plain class would have.
#[derive(Clone, Debug)]
pub struct RustInstance {
    /// The `Object::Class` this is an instance of.
    pub class: HeapPtr,
    /// The class's type arguments, realized at construction, in the class's
    /// parameter order. Empty for a non-generic class, which allocates
    /// nothing. Thin (one word) so the latch below fits `Object`'s 64 bytes
    /// even where `HeapPtr` carries a debug epoch.
    pub class_type_args: thin_vec::ThinVec<crate::RealizedTy>,
    pub payload: RustPayload,
    /// BEP-042 `cleanup` run-once latch, the counterpart of a field-backed
    /// instance's CLEANED header bit: `false` when built, set by the first
    /// `cleanup` invocation. A deep copy starts unset.
    pub cleaned: crate::CleanupLatch,
}

/// The state type of each of the standard library's rust classes, at the
/// class's BAML path: `baml.regex.Regex` keeps a [`payload::baml::regex::Regex`].
/// What a native reads from, and builds, an instance of the class. Each
/// converts to and from a [`RustPayload`] through [`PayloadState`]. The
/// generated glue names a class's state by this path alone, so a rust class
/// with no state type here fails to build.
///
/// A class whose state is a type of a crate above this one keeps an
/// `Arc<dyn BexRustData>`, which its natives downcast.
#[allow(non_snake_case)]
pub mod payload {
    pub mod ai {
        use std::sync::Arc;

        /// An `ai.Prompt`'s rendered prompt, immutable and shared.
        pub type Prompt = Arc<crate::PromptAst>;
        /// An `ai.OutputFormat`: the platform's schema of an output type.
        pub type OutputFormat = Arc<dyn crate::resource::OutputFormatResource>;
    }

    pub mod baml {
        pub mod crypto {
            use std::sync::Arc;

            /// A `baml.crypto.Sha256`'s compression state, the VM's own.
            pub type Sha256 = Arc<crate::OwnedState<sha2::Sha256>>;
            /// A `baml.crypto.Aes256GcmSiv`'s key schedule, which never changes.
            pub type Aes256GcmSiv = Arc<aes_gcm_siv::Aes256GcmSiv>;
            /// A `baml.crypto.Aes128GcmSiv`'s key schedule, which never changes.
            pub type Aes128GcmSiv = Arc<aes_gcm_siv::Aes128GcmSiv>;
            /// A `baml.crypto.ChaCha20Poly1305`'s key, which never changes.
            pub type ChaCha20Poly1305 = Arc<chacha20poly1305::ChaCha20Poly1305>;
            /// A `baml.crypto.XChaCha20Poly1305`'s key, which never changes.
            pub type XChaCha20Poly1305 = Arc<chacha20poly1305::XChaCha20Poly1305>;
        }

        pub mod csv {
            use std::sync::Arc;

            /// A `baml.csv.Record`'s parsed cells, which never change.
            pub type Record = Arc<crate::CsvRecord>;
            /// A `baml.csv.Reader`'s state, which its reader shares with every
            /// copy: it is tied to the reader's file. Growth is charged when it
            /// is locked.
            pub type _ReaderState = Arc<crate::MeteredMutex<crate::csv::ReaderState>>;
            /// A `baml.csv.Writer`'s state, shared like a reader's.
            pub type _WriterState = Arc<crate::MeteredMutex<crate::csv::WriterState>>;
        }

        pub mod fs {
            use std::sync::Arc;

            /// A `baml.fs.File`: the platform's open file, which every holder
            /// shares.
            pub type File = Arc<dyn crate::resource::FileResource>;
            /// A `baml.fs.Lock`: the platform's held lock.
            pub type Lock = Arc<dyn crate::resource::LockResource>;
        }

        pub mod glob {
            use std::sync::Arc;

            /// A `baml.glob.Glob`: the platform's compiled pattern.
            pub type Glob = Arc<dyn crate::resource::GlobResource>;
        }

        pub mod hash {
            use std::sync::Arc;

            /// A `baml.hash.DefaultHasher`'s state, the VM's own.
            pub type DefaultHasher = Arc<crate::OwnedState<std::hash::DefaultHasher>>;
        }

        pub mod host {
            use std::sync::Arc;

            /// A `baml.host.Value`: the host's reference to its own value,
            /// which every holder shares.
            pub type Value = Arc<bex_resource_types::HostValueArc>;
        }

        pub mod http {
            use std::sync::Arc;

            /// A `baml.http.Response`'s body: the platform's, which every
            /// holder shares (a body is read at most once).
            pub type _ResponseBody = Arc<dyn crate::resource::ResponseBodyResource>;
            /// A `baml.http.SseStream`'s state: the platform's event stream,
            /// which every holder shares.
            pub type _SseState = Arc<dyn crate::resource::SseStateResource>;
            /// A `baml.http.Server`'s bound listener, which every holder shares.
            pub type _ServerState = Arc<crate::http::ServerState>;
            /// A `baml.http.TlsConfig`'s parsed keys, immutable and shared.
            pub type _TlsKeys = Arc<crate::http::TlsKeys>;
        }

        pub mod net {
            use std::sync::Arc;

            /// A `baml.net.TcpStream`: the platform's connection, which every
            /// holder shares.
            pub type TcpStream = Arc<dyn crate::resource::TcpStreamResource>;
            /// A `baml.net.TcpListener`: the platform's listener, which every
            /// holder shares.
            pub type TcpListener = Arc<dyn crate::resource::TcpListenerResource>;
            /// A `baml.net.UdpSocket`: the platform's socket, which every
            /// holder shares.
            pub type UdpSocket = Arc<dyn crate::resource::UdpSocketResource>;
        }

        pub mod random {
            use std::sync::Arc;

            /// A `baml.random.Xoshiro256PlusPlus`'s generator state, the VM's
            /// own.
            pub type Xoshiro256PlusPlus = Arc<crate::OwnedState<rand_xoshiro::Xoshiro256PlusPlus>>;
            /// A `baml.random.ChaCha20`'s generator state, the VM's own.
            pub type ChaCha20 = Arc<crate::OwnedState<rand_chacha::ChaCha20Rng>>;
        }

        pub mod regex {
            use std::sync::Arc;

            /// A `baml.regex.Regex`'s compiled program, which never changes.
            pub type Regex = Arc<sys_regex::Program>;
        }

        pub mod sap {
            use std::sync::Arc;

            /// A `baml.sap._ParseCache`'s parser model, built in `bex_vm`.
            pub type _ParseCache = Arc<dyn crate::BexRustData>;
        }

        pub mod spawn {
            use std::sync::Arc;

            /// A `baml.spawn.CancelToken`'s sources, which every holder shares
            /// with the tasks it cancels.
            pub type CancelToken = Arc<crate::cancellation::CancelTokenState>;
        }

        pub mod sync {
            use std::sync::Arc;

            /// A `baml.sync.Semaphore`'s admission state, which every holder
            /// shares: the sharing is what a semaphore is.
            pub type Semaphore = Arc<crate::LimitInner>;
            /// A `baml.sync.Permit`'s slot, held or queued for. Shared with the
            /// semaphore's queue, which grants it.
            pub type Permit = Arc<crate::PermitState>;
            /// A `baml.sync.Ticket`: a task's place in line for contended keys,
            /// shared with the lock table that grants it.
            pub type Ticket = Arc<crate::Waiter>;
        }

        pub mod sys {
            use std::sync::Arc;

            /// A `baml.sys.Process`'s child: the platform's running process,
            /// which every holder shares.
            pub type _SubprocessState = Arc<dyn crate::resource::SubprocessStateResource>;
            /// A `baml.sys.ReadPipe`: the platform's pipe, which every holder
            /// shares.
            pub type ReadPipe = Arc<dyn crate::resource::ReadPipeResource>;
            /// A `baml.sys.WritePipe`: the platform's pipe, which every holder
            /// shares.
            pub type WritePipe = Arc<dyn crate::resource::WritePipeResource>;
        }

        pub mod ws {
            use std::sync::Arc;

            /// A `baml.ws.WebSocket`: the platform's connected socket, which
            /// every holder shares.
            pub type WebSocket = Arc<dyn crate::resource::WebSocketResource>;
        }
    }

    pub mod reflect {
        use std::sync::Arc;

        /// A `reflect.CompileArtifact`'s slot, built in `bex_vm`.
        pub type CompileArtifact = Arc<dyn crate::BexRustData>;

        pub mod class {
            use std::sync::Arc;

            /// A `reflect.class.Builder`'s state, which every copy of the
            /// builder shares: it is one definition being built.
            pub type _BuilderState = Arc<crate::MeteredMutex<crate::class_builder::BuilderState>>;
        }

        pub mod interface {
            /// A `reflect.interface.Implementation`'s witness, which never
            /// changes: linking a field builds a new one. It holds heap edges.
            pub type Implementation = Box<crate::InterfaceWitness>;
        }
    }

    pub mod trace {
        use std::sync::Arc;

        /// A `trace.SpanId`'s recording key, a value compared by what it
        /// names.
        pub type SpanId = Arc<crate::trace::SpanId>;
        /// A `trace.Options`'s settings, which never change: a builder makes
        /// new options.
        pub type Options = Arc<crate::trace::TraceOptionsData>;
        /// A `trace.ReservedSpan`'s reservation, whose single attachment every
        /// holder shares.
        pub type ReservedSpan = Arc<crate::trace::ReservedSpanData>;
        /// A `trace.Span`'s recording, built above this crate.
        pub type Span = Arc<dyn crate::BexRustData>;
    }
}

/// The state behind a rust class's instance.
///
/// Cloning a payload shares its state. A deep copy asks the state itself
/// ([`RustPayload::deep_copy`]).
#[derive(Clone)]
pub enum RustPayload {
    /// A Rust value the runtime reaches only through [`BexRustData`].
    Data(Arc<dyn BexRustData>),
    /// A `reflect.interface.Implementation`'s witness, which never changes:
    /// linking a field builds a new one. It holds a heap edge, which the
    /// collector rewrites in place, so it cannot sit behind a shared `Arc`.
    InterfaceWitness(Box<crate::InterfaceWitness>),
}

impl RustPayload {
    /// A payload holding `state`.
    pub fn new<T: BexRustData>(state: Arc<T>) -> Self {
        Self::Data(state)
    }

    /// The state, if it is of type `T`.
    pub fn downcast_ref<T: BexRustData>(&self) -> Option<&T> {
        match self {
            Self::Data(data) => data.downcast_ref::<T>(),
            Self::InterfaceWitness(_) => None,
        }
    }

    /// The state as a shared `Arc<T>`, if it is of type `T`, so a native can
    /// keep it while it borrows `&mut BexVm` to allocate.
    pub fn share<T: BexRustData>(&self) -> Option<Arc<T>> {
        match self {
            Self::Data(data) => Arc::clone(data).downcast_payload::<T>().ok(),
            Self::InterfaceWitness(_) => None,
        }
    }

    /// Whether the state is of type `T`.
    pub fn is<T: BexRustData>(&self) -> bool {
        self.downcast_ref::<T>().is_some()
    }

    /// The copy `baml.deep_copy` makes: state the instance owns outright is
    /// copied, and any other state is shared.
    #[must_use]
    pub fn deep_copy(&self) -> Self {
        match self {
            Self::Data(data) => Self::Data(data.deep_copy().unwrap_or_else(|| Arc::clone(data))),
            Self::InterfaceWitness(witness) => Self::InterfaceWitness(witness.clone()),
        }
    }

    /// The traced request this payload belongs to, if it belongs to one: a
    /// resource reports its own, and plain state belongs to none.
    pub fn network(&self) -> Option<&crate::network::NetworkContext> {
        match self {
            Self::Data(data) => data.network(),
            Self::InterfaceWitness(_) => None,
        }
    }

    /// The type of the state this payload holds. For reporting a payload
    /// that is not the type a caller expected.
    pub fn payload_type_id(&self) -> std::any::TypeId {
        match self {
            Self::Data(data) => data.payload_type_id(),
            Self::InterfaceWitness(_) => std::any::TypeId::of::<crate::InterfaceWitness>(),
        }
    }

    /// The name of the state's type, for diagnostics.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Data(data) => data.type_name(),
            Self::InterfaceWitness(_) => "InterfaceWitness",
        }
    }
}

/// The type only: a payload's contents (a cipher's key, a hasher's state)
/// are nothing to print.
impl std::fmt::Debug for RustPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RustPayload")
            .field(&self.type_name())
            .finish()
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
    /// Whether `class` (the declaration at [`Self::class`]) can have this
    /// instance: the class is a rust class, and the instance is built at as
    /// many type arguments as the class declares. Checked wherever an
    /// instance enters the heap.
    #[must_use]
    pub fn fits(&self, class: &crate::Class) -> bool {
        matches!(class.body, crate::ClassBody::Rust)
            && self.class_type_args.len() == class.generic_param_count
    }
}

/// The state's type: an address would make messages that print an instance
/// differ from run to run.
impl std::fmt::Display for RustInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<rust instance holding {}>", self.payload.type_name())
    }
}
