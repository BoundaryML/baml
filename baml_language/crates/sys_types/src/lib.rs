use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
pub use bex_external_types::{
    AsBexExternalValue, BexExternalValue, Handle, HostCallCompletion, HostException, HostOutcome,
};
pub use bex_heap::BexHeap;
pub use bex_vm_types::{
    BexRustData, Meter, MeteredMutex, OpOutput, RetainedBytes, RetainedFootprint, RustDataArc,
    SysOp, TestRustData, http, resource,
};
pub use tokio_util::sync::CancellationToken;

pub mod http_readers;
pub mod network;
pub mod process_signals;
pub mod sse;

pub enum ResolveOutcome<'a, T> {
    Found(&'a str, &'a T),
    Ambiguous,
    NotFound,
}

impl<'a, T> ResolveOutcome<'a, T> {
    pub fn found(self) -> Option<(&'a str, &'a T)> {
        match self {
            Self::Found(k, v) => Some((k, v)),
            Self::Ambiguous | Self::NotFound => None,
        }
    }
}

pub fn resolve_name<'a, T>(
    map: &'a std::collections::HashMap<String, T>,
    name: &str,
) -> ResolveOutcome<'a, T> {
    if let Some((k, v)) = map.get_key_value(name) {
        return ResolveOutcome::Found(k.as_str(), v);
    }
    let qualified = format!("user.{name}");
    if let Some((k, v)) = map.get_key_value(&qualified) {
        return ResolveOutcome::Found(k.as_str(), v);
    }
    let suffix = format!(".{name}");
    let mut matches = map.iter().filter(|(k, _)| k.ends_with(&suffix));
    let Some(first) = matches.next() else {
        return ResolveOutcome::NotFound;
    };
    if matches.next().is_some() {
        return ResolveOutcome::Ambiguous;
    }
    ResolveOutcome::Found(first.0.as_str(), first.1)
}

#[allow(warnings, clippy::all, clippy::pedantic)]
pub mod generated {

    pub use bex_external_types::{AsBexExternalValue, BexExternalValue};
    pub use bex_heap::{AccessError, BexClass, BexValue, BuiltinClass, PermitProof};
    pub use bex_vm_types::{self, SysOp};

    pub use crate::{
        BexHeap, CallId, FromOpValue, OpError, OpValue, SysOpContext, SysOpFn, SysOpOutput,
        SysOpResult,
    };

    include!(concat!(env!("OUT_DIR"), "/io_generated.rs"));
}

#[allow(warnings, clippy::all, clippy::pedantic)]
pub mod runtime_io {
    pub use bex_external_types::BexExternalValue;

    pub use super::generated::owned;

    include!(concat!(env!("OUT_DIR"), "/runtime_io.rs"));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallId(pub u64);

static NEXT_CALL_ID: AtomicU64 = AtomicU64::new(1_000_000);

impl CallId {
    #[inline]
    pub fn next() -> Self {
        CallId(
            NEXT_CALL_ID
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .unwrap_or(0),
        )
    }
}

impl std::fmt::Display for CallId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CallId({})", self.0)
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct OpError {
    pub fn_name: SysOp,
    pub payload: OpErrorPayload,
}

#[derive(Debug, PartialEq, Clone)]
pub enum OpErrorPayload {
    Vm(bex_vm_types::errors::VmRustFnError),
    Engine(Box<BexExternalValue>),
    Host(HostOutcome),
}

impl OpErrorPayload {
    fn display_summary(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn thrown(
            f: &mut std::fmt::Formatter<'_>,
            who: &str,
            value: &BexExternalValue,
        ) -> std::fmt::Result {
            match value {
                BexExternalValue::Instance {
                    class_name, fields, ..
                } => {
                    let message = fields.get("message").and_then(|v| match v {
                        BexExternalValue::String(s) => Some(s.as_str()),
                        _ => None,
                    });
                    match message {
                        Some(m) => write!(f, "{who} thrown {class_name}: {m}"),
                        None => write!(f, "{who} thrown {class_name}"),
                    }
                }
                other => write!(f, "{who} thrown {other:?}"),
            }
        }
        match self {
            Self::Vm(e) => std::fmt::Display::fmt(e, f),
            Self::Engine(value) => thrown(f, "engine", value),
            Self::Host(HostOutcome::Thrown(value)) => thrown(f, "host", value),
            Self::Host(HostOutcome::Raised(exception)) => write!(
                f,
                "host raised {} ({}): {}",
                exception.class_name, exception.language, exception.message
            ),
        }
    }
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "failed to call {}: ", self.fn_name)?;
        self.payload.display_summary(f)
    }
}

impl std::error::Error for OpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.payload {
            OpErrorPayload::Vm(e) => e.source(),
            OpErrorPayload::Engine(_) | OpErrorPayload::Host(_) => None,
        }
    }
}

impl OpError {
    fn cancelled(operation: SysOp) -> Self {
        Self {
            fn_name: operation,
            payload: OpErrorPayload::Vm(bex_vm_types::errors::VmRustFnError::Panic(
                bex_vm_types::errors::VmPanic::Cancelled,
            )),
        }
    }

    pub fn new(fn_name: SysOp, kind: impl Into<bex_vm_types::errors::VmRustFnError>) -> Self {
        Self {
            fn_name,
            payload: OpErrorPayload::Vm(kind.into()),
        }
    }

    pub fn engine_thrown(fn_name: SysOp, value: BexExternalValue) -> Self {
        Self {
            fn_name,
            payload: OpErrorPayload::Engine(Box::new(value)),
        }
    }

    pub fn host_outcome(fn_name: SysOp, outcome: HostOutcome) -> Self {
        Self {
            fn_name,
            payload: OpErrorPayload::Host(outcome),
        }
    }

    pub fn from_completion(
        fn_name: SysOp,
        completion: HostCallCompletion,
    ) -> Result<BexExternalValue, Self> {
        match completion {
            HostCallCompletion::Returned(value) => Ok(*value),
            HostCallCompletion::Host(outcome) => Err(Self::host_outcome(fn_name, outcome)),
            HostCallCompletion::ContractViolation(message) => Err(Self::new(
                fn_name,
                bex_vm_types::errors::VmPanic::HostContractViolation {
                    message,
                    class_name: None,
                    language: None,
                },
            )),
            HostCallCompletion::BridgeFailure(message) => Err(Self::new(
                fn_name,
                bex_vm_types::errors::VmInternalError::BridgeFailure { message },
            )),
        }
    }
}

pub use bex_vm_types::{
    SysOpErrorCategory, SysOpPanicCategory,
    errors::{VmBamlError, VmInternalError, VmPanic, VmRustFnError},
};

#[derive(Debug)]
pub struct OpErrorBody {
    pub payload: OpErrorPayload,
}

impl OpErrorBody {
    pub fn into_op_error(self, fn_name: SysOp) -> OpError {
        OpError {
            fn_name,
            payload: self.payload,
        }
    }
}

impl std::fmt::Display for OpErrorBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.payload.display_summary(f)
    }
}

impl<E: Into<bex_vm_types::errors::VmRustFnError>> From<E> for OpErrorBody {
    fn from(kind: E) -> Self {
        Self {
            payload: OpErrorPayload::Vm(kind.into()),
        }
    }
}

impl From<OpError> for OpErrorBody {
    fn from(op_err: OpError) -> Self {
        Self {
            payload: op_err.payload,
        }
    }
}

pub type OpFuture = Pin<Box<dyn Future<Output = Result<OpValue, OpError>> + Send>>;

#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "the external arm is nearly every result; boxing it would allocate for each one"
)]
pub enum OpValue {
    External(BexExternalValue),
    RustInstance {
        class: baml_base::LangItem,
        payload: bex_vm_types::RustPayload,
    },
    Instance {
        class: baml_base::LangItem,
        fields: Vec<OpValue>,
    },
}

impl From<BexExternalValue> for OpValue {
    fn from(value: BexExternalValue) -> Self {
        Self::External(value)
    }
}

impl OpValue {
    pub fn describe(&self) -> String {
        match self {
            Self::External(value) => value.type_name().to_string(),
            Self::RustInstance { class, .. } | Self::Instance { class, .. } => class.to_string(),
        }
    }
}

pub trait FromOpValue: Sized {
    fn from_op_value(value: OpValue) -> Result<Self, bex_heap::AccessError>;
}

#[allow(clippy::large_enum_variant)]
pub enum SysOpResult {
    Ready(Result<OpValue, OpError>),
    Async(OpFuture),
}

#[allow(clippy::large_enum_variant)]
pub enum SysOpOutput<T = BexExternalValue> {
    Ready(Result<T, bex_vm_types::errors::VmRustFnError>),
    Async(Pin<Box<dyn Future<Output = Result<T, OpErrorBody>> + Send>>),
}

impl<T> SysOpOutput<T> {
    pub fn ok(value: T) -> Self {
        Self::Ready(Ok(value))
    }

    pub fn err(err: impl Into<bex_vm_types::errors::VmRustFnError>) -> Self {
        Self::Ready(Err(err.into()))
    }
}

impl<T: Send + 'static> SysOpOutput<T> {
    pub fn async_op(
        fut: impl Future<Output = Result<T, bex_vm_types::errors::VmRustFnError>> + Send + 'static,
    ) -> Self {
        Self::Async(Box::pin(
            async move { fut.await.map_err(OpErrorBody::from) },
        ))
    }

    pub fn async_op_with_throw(
        fut: impl Future<Output = Result<T, OpErrorBody>> + Send + 'static,
    ) -> Self {
        Self::Async(Box::pin(fut))
    }
}

impl<T: AsBexExternalValue + Send + 'static> SysOpOutput<T> {
    pub fn into_result(self, op: SysOp) -> SysOpResult {
        match self {
            Self::Ready(Ok(v)) => SysOpResult::Ready(Ok(v.into_bex_external_value().into())),
            Self::Ready(Err(err)) => SysOpResult::Ready(Err(OpError::new(op, err))),
            Self::Async(fut) => SysOpResult::Async(Box::pin(async move {
                fut.await
                    .map(|v| v.into_bex_external_value().into())
                    .map_err(|body| body.into_op_error(op))
            })),
        }
    }
}

impl<T: Send + 'static> SysOpOutput<T> {
    pub fn into_result_mapped<V: Into<OpValue>>(
        self,
        op: SysOp,
        f: impl Fn(T) -> V + Send + 'static,
    ) -> SysOpResult {
        match self {
            Self::Ready(Ok(v)) => SysOpResult::Ready(Ok(f(v).into())),
            Self::Ready(Err(err)) => SysOpResult::Ready(Err(OpError::new(op, err))),
            Self::Async(fut) => SysOpResult::Async(Box::pin(async move {
                fut.await
                    .map(|v| f(v).into())
                    .map_err(|body| body.into_op_error(op))
            })),
        }
    }
}

impl<T: Send + 'static> From<bex_vm_types::OpOutput<T>> for SysOpOutput<T> {
    fn from(output: bex_vm_types::OpOutput<T>) -> Self {
        match output {
            bex_vm_types::OpOutput::Ready(result) => Self::Ready(result),
            bex_vm_types::OpOutput::Async(future) => {
                Self::Async(Box::pin(
                    async move { future.await.map_err(OpErrorBody::from) },
                ))
            }
        }
    }
}

pub type SysOpFn = Arc<
    dyn for<'a> Fn(
            &Arc<BexHeap>,
            bex_heap::PermitProof<'a>,
            Vec<bex_heap::BexValue<'a>>,
            &SysOpContext,
            CallId,
        ) -> SysOpResult
        + Send
        + Sync,
>;

#[async_trait]
pub trait VmSpawner<E: Send + Sync + 'static = Box<dyn Send + Sync + 'static>>:
    Send + Sync
{
    fn capture_invocation(&self) -> Option<Arc<dyn BexRustData>> {
        None
    }
    async fn spawn_with_function(
        self: Arc<Self>,
        function_name: String,
        args: Vec<OpValue>,
        cancel: CancellationToken,
    ) -> Result<OpValue, E>;

    async fn spawn_with_callable(
        self: Arc<Self>,
        callable: bex_external_types::Handle,
        args: Vec<OpValue>,
        cancel: CancellationToken,
    ) -> Result<OpValue, E>;
}

pub struct SysOpContext<E: Send + Sync + 'static = Box<dyn Send + Sync + 'static>> {
    pub llm_functions: Arc<std::collections::HashMap<String, LlmFunctionInfo>>,

    pub cancel: CancellationToken,

    pub class_definitions: Arc<indexmap::IndexMap<DefKey, ClassDefinition>>,

    pub enum_definitions: Arc<indexmap::IndexMap<DefKey, EnumDefinition>>,

    pub type_alias_definitions: Arc<indexmap::IndexMap<DefKey, SapTy>>,

    pub llm_shapes: Arc<indexmap::IndexMap<SapTy, SapTy>>,

    pub spawner: Arc<dyn VmSpawner<E>>,

    pub runtime_io: Arc<dyn runtime_io::RuntimeIo>,

    pub network: Option<network::NetworkContext>,
    pub http_readers: Arc<http_readers::HttpReaders>,
}

impl<E: Send + Sync + 'static> Clone for SysOpContext<E> {
    fn clone(&self) -> Self {
        Self {
            llm_functions: self.llm_functions.clone(),
            cancel: self.cancel.clone(),
            class_definitions: self.class_definitions.clone(),
            enum_definitions: self.enum_definitions.clone(),
            type_alias_definitions: self.type_alias_definitions.clone(),
            llm_shapes: self.llm_shapes.clone(),
            spawner: self.spawner.clone(),
            runtime_io: self.runtime_io.clone(),
            network: self.network.clone(),
            http_readers: self.http_readers.clone(),
        }
    }
}

#[derive(Clone)]
pub struct EngineSysOpContext {
    pub http_readers: Arc<http_readers::HttpReaders>,
    pub llm_functions: Arc<std::collections::HashMap<String, LlmFunctionInfo>>,

    pub class_definitions: Arc<indexmap::IndexMap<DefKey, ClassDefinition>>,

    pub enum_definitions: Arc<indexmap::IndexMap<DefKey, EnumDefinition>>,

    pub type_alias_definitions: Arc<indexmap::IndexMap<DefKey, SapTy>>,

    pub runtime_io: Arc<dyn runtime_io::RuntimeIo>,
}

pub struct LlmFunctionInfo {
    pub return_type: SapTy,
}

pub type SapTy = baml_type::RuntimeTy<baml_type::TaggedTypeName>;

pub type DefKey = baml_type::TaggedTypeName;

pub type SapTyTemplate = baml_type::TyTemplate<baml_type::TaggedTypeName>;

#[derive(Clone, Debug)]
pub struct ClassDefinition {
    pub name: String,
    pub description: Option<String>,
    pub docstring: Option<String>,
    pub alias: Option<String>,
    pub body: ClassDefinitionBody,
    pub stream_done: bool,
    pub media: Option<baml_type::MediaKind>,
}

#[derive(Clone, Debug)]
pub enum ClassDefinitionBody {
    Fields(Vec<ClassFieldDefinition>),
    RuntimeOwned,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug)]
pub struct ClassFieldDefinition {
    pub name: String,
    pub field_type: SapTy,
    pub field_template: Option<SapTyTemplate>,
    pub description: Option<String>,
    pub docstring: Option<String>,
    pub alias: Option<String>,
    pub skip: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub stream_done: bool,
    pub must_exist: bool,
}

#[derive(Clone, Debug)]
pub struct EnumDefinition {
    pub name: String,
    pub description: Option<String>,
    pub docstring: Option<String>,
    pub alias: Option<String>,
    pub declared_variants: Vec<EnumVariantDefinition>,
}

impl EnumDefinition {
    pub fn variants(&self) -> impl Iterator<Item = &EnumVariantDefinition> {
        self.declared_variants
            .iter()
            .filter(|variant| !variant.skip)
    }
}

#[derive(Clone, Debug)]
pub struct EnumVariantDefinition {
    pub name: String,
    pub description: Option<String>,
    pub docstring: Option<String>,
    pub alias: Option<String>,
    pub skip: bool,
    pub json_rename: Option<String>,
}

pub use baml_type::json_inhabit::JsonNaming;

impl EnumVariantDefinition {
    pub fn rendered_description(&self) -> Option<String> {
        rendered_enum_variant_description(self.description.as_deref(), self.docstring.as_deref())
    }
}

pub fn rendered_enum_variant_description(
    description: Option<&str>,
    docstring: Option<&str>,
) -> Option<String> {
    let docs = [description, docstring]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|docs| !docs.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!docs.is_empty()).then_some(docs)
}

impl SysOpContext {
    pub fn empty() -> Self {
        struct NeverSpawner;
        #[async_trait]
        impl VmSpawner for NeverSpawner {
            async fn spawn_with_function(
                self: Arc<Self>,
                _function_name: String,
                _args: Vec<OpValue>,
                _cancel: CancellationToken,
            ) -> Result<OpValue, Box<dyn Send + Sync + 'static>> {
                Err(Box::new(
                    "VmSpawner::spawn_with_function called on NeverSpawner (empty/test context)",
                ))
            }

            async fn spawn_with_callable(
                self: Arc<Self>,
                _callable: bex_external_types::Handle,
                _args: Vec<OpValue>,
                _cancel: CancellationToken,
            ) -> Result<OpValue, Box<dyn Send + Sync + 'static>> {
                Err(Box::new(
                    "VmSpawner::spawn_with_callable called on NeverSpawner (empty/test context)",
                ))
            }
        }
        Self {
            llm_functions: Arc::new(std::collections::HashMap::new()),
            cancel: CancellationToken::new(),
            class_definitions: Arc::new(indexmap::IndexMap::<DefKey, ClassDefinition>::new()),
            enum_definitions: Arc::new(indexmap::IndexMap::<DefKey, EnumDefinition>::new()),
            type_alias_definitions: Arc::new(indexmap::IndexMap::<DefKey, SapTy>::new()),
            llm_shapes: Arc::new(indexmap::IndexMap::new()),
            spawner: Arc::new(NeverSpawner),
            runtime_io: Arc::new(runtime_io::NoopRuntimeIo),
            network: None,
            http_readers: Arc::default(),
        }
    }
}

impl EngineSysOpContext {
    pub fn to_op_context(
        &self,
        cancel: CancellationToken,
        spawner: Arc<dyn VmSpawner>,
    ) -> SysOpContext {
        SysOpContext {
            llm_functions: self.llm_functions.clone(),
            cancel,
            class_definitions: self.class_definitions.clone(),
            enum_definitions: self.enum_definitions.clone(),
            type_alias_definitions: self.type_alias_definitions.clone(),
            llm_shapes: Arc::new(indexmap::IndexMap::new()),
            spawner,
            runtime_io: self.runtime_io.clone(),
            network: None,
            http_readers: self.http_readers.clone(),
        }
    }
}

pub struct CompletionHandle(tokio::sync::oneshot::Sender<Result<BexExternalValue, OpError>>);

impl CompletionHandle {
    pub fn complete(self, result: Result<BexExternalValue, OpError>) {
        let _ = self.0.send(result);
    }
}

pub type HostCompletion = Pin<Box<dyn Future<Output = Result<BexExternalValue, OpError>> + Send>>;

impl CompletionHandle {
    pub fn pending(operation: SysOp) -> (HostCompletion, Self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let future =
            Box::pin(async move { rx.await.unwrap_or(Err(OpError::cancelled(operation))) });
        (future, Self(tx))
    }
}

impl SysOpResult {
    pub fn pending(operation: SysOp) -> (Self, CompletionHandle) {
        let (completion, handle) = CompletionHandle::pending(operation);
        let future = Box::pin(async move { completion.await.map(OpValue::External) });
        (SysOpResult::Async(future), handle)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn map(pairs: &[(&str, i32)]) -> HashMap<String, i32> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
    }

    #[test]
    fn resolve_name_exact_match_wins() {
        let m = map(&[("main", 1), ("user.main", 2)]);
        match resolve_name(&m, "main") {
            ResolveOutcome::Found(k, v) => {
                assert_eq!(k, "main");
                assert_eq!(*v, 1);
            }
            _ => panic!("expected Found(main, 1)"),
        }
    }

    #[test]
    fn resolve_name_user_prefix_fallback() {
        let m = map(&[("user.main", 2), ("baml.json.stringify", 3)]);
        match resolve_name(&m, "main") {
            ResolveOutcome::Found(k, v) => {
                assert_eq!(k, "user.main");
                assert_eq!(*v, 2);
            }
            _ => panic!("expected Found(user.main, 2)"),
        }
    }

    #[test]
    fn resolve_name_suffix_scan_unique() {
        let m = map(&[("user.lorem.Summarize", 7), ("baml.json.stringify", 3)]);
        match resolve_name(&m, "Summarize") {
            ResolveOutcome::Found(k, v) => {
                assert_eq!(k, "user.lorem.Summarize");
                assert_eq!(*v, 7);
            }
            _ => panic!("expected Found(user.lorem.Summarize, 7)"),
        }
    }

    #[test]
    fn resolve_name_suffix_scan_ambiguous() {
        let m = map(&[("a.Foo", 1), ("b.Foo", 2)]);
        assert!(matches!(resolve_name(&m, "Foo"), ResolveOutcome::Ambiguous));
    }

    #[test]
    fn resolve_name_not_found() {
        let m = map(&[("user.main", 1)]);
        assert!(matches!(resolve_name(&m, "Nope"), ResolveOutcome::NotFound));
    }

    #[test]
    fn resolve_name_exact_beats_suffix() {
        let m = map(&[("baml.json.stringify", 1), ("user.lorem.stringify", 2)]);
        match resolve_name(&m, "baml.json.stringify") {
            ResolveOutcome::Found(k, v) => {
                assert_eq!(k, "baml.json.stringify");
                assert_eq!(*v, 1);
            }
            _ => panic!("expected Found(baml.json.stringify, 1)"),
        }
    }

    #[test]
    fn resolve_outcome_found_collapses_ambiguous_to_none() {
        let m = map(&[("a.Foo", 1), ("b.Foo", 2)]);
        assert!(resolve_name(&m, "Foo").found().is_none());
        assert!(resolve_name(&m, "Nope").found().is_none());
        assert!(resolve_name(&m, "a.Foo").found().is_some());
    }

    #[tokio::test]
    async fn test_completion_handle() {
        let (result, handle) = SysOpResult::pending(SysOp::BamlSysShell);

        tokio::spawn(async move {
            handle.complete(Ok(BexExternalValue::String("done".into())));
        });

        match result {
            SysOpResult::Async(fut) => {
                let value = fut.await.unwrap();
                assert!(
                    matches!(value, OpValue::External(BexExternalValue::String(s)) if s.as_str() == "done")
                );
            }
            SysOpResult::Ready(_) => panic!("Expected Async result"),
        }
    }

    #[test]
    fn all_sys_ops_have_contract_metadata() {
        use bex_vm_types::SysOp;
        let ops = [SysOp::BamlFsOpen, SysOp::BamlHttpFetch, SysOp::BamlEnvGet];
        for op in ops {
            let cats = op.allowed_error_categories();
            let panics = op.allowed_panic_categories();
            assert!(
                !cats.is_empty() || !panics.is_empty(),
                "sys_op {op} should have at least one contract category",
            );
        }
    }

    #[test]
    fn category_mapping_covers_all_variants() {
        use bex_vm_types::errors::VmBamlError;
        let variants = vec![
            VmBamlError::InvalidArgument {
                message: "bad arg".into(),
            },
            VmBamlError::ParseError {
                message: "parse fail".into(),
            },
            VmBamlError::Io {
                message: "io error".into(),
            },
            VmBamlError::Timeout {
                message: "t".into(),
                duration: Some(std::time::Duration::from_secs(1)),
                timeout_type: "timeout".into(),
            },
            VmBamlError::Unsupported {
                message: "u".into(),
            },
            VmBamlError::AccessError {
                message: "a".into(),
            },
            VmBamlError::RenderPrompt {
                message: "r".into(),
            },
            VmBamlError::LlmClient {
                message: "l".into(),
            },
            VmBamlError::HostCallable {
                class_name: "C".into(),
                message: "hc".into(),
                traceback: None,
                language: None,
                handle: bex_external_types::HostValueArc::new(
                    bex_external_types::HostKey::new(1).expect("nonzero"),
                    bex_external_types::HostValueKind::Opaque,
                ),
            },
        ];
        for v in &variants {
            let _ = v.category();
        }
    }
}
