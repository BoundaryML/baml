// ============================================================================
// IO pipeline (generated from .baml files via baml_builtins2_codegen)
// ============================================================================

// SysOps struct, IO traits (IoClassFsFile, IoNamespaceFs, etc.),
// view/owned types, from_impl, all_host_unavailable — all generated from
// `.baml` IO `rust function` definitions by `baml_builtins2_codegen`.
#[allow(
    dead_code,
    non_snake_case,
    unreachable_pub,
    unused_imports,
    unused_variables,
    unused_parens,
    clippy::all,
    clippy::wildcard_imports,
    clippy::pub_underscore_fields,
    clippy::used_underscore_binding,
    clippy::redundant_closure_for_method_calls,
    clippy::redundant_clone,
    clippy::used_underscore_items,
    clippy::implicit_clone
)]
pub mod io {
    use std::sync::Arc;

    pub use bex_heap::{AccessError, BexClass, BexValue, BuiltinClass, PermitProof};
    pub use bex_vm_types::{ObjectType, SysOp, types::Type};
    // Owned structs are generated once in sys_types and re-exported here
    // so that `io::owned::ai::*` paths continue to work.
    pub use sys_types::generated::owned;
    pub use sys_types::{
        AsBexExternalValue, BexExternalValue, BexHeap, CallId, OpError, SysOpContext, SysOpFn,
        SysOpOutput, SysOpResult, VmBamlError, VmInternalError, VmPanic, VmRustFnError,
    };

    include!(concat!(env!("OUT_DIR"), "/io_generated.rs"));
}

// ============================================================================
// RuntimeIo adapter (generated from .baml files via baml_builtins2_codegen)
// ============================================================================
// Every IO `rust function` in the builtin .baml files is used by
// `baml_builtins2_codegen` to generate the `RuntimeIo` trait (in
// `sys_types::runtime_io`). RuntimeIo is a flat, typed async interface to the
// sys-ops -- no VM plumbing (BexHeap, SysOpContext, CallId) in its signatures.
// A `rust class` instance's operations are methods of its resource trait
// instead; the trait's docs name every sys-op it leaves out.
// Callers take `&dyn RuntimeIo` to call into the runtime IO layer (HTTP, env,
// filesystem, shell) without coupling to the VM.
//
// The generated `RuntimeIoAdapter` below bridges the trait to the underlying
// `SysOpFn` pointers by marshaling typed args through `BexExternalValue`.
//
// The trait carries `UnwindSafe + RefUnwindSafe` bounds because the AWS SDK's
// `HttpConnector` trait requires them on provider objects that store
// `Arc<dyn RuntimeIo>`. The adapter has a manual `impl UnwindSafe` -- this is
// safe because it holds only `Arc` clones (no interior mutability of its own)
// and we never catch panics across the SysOpFn boundary.
// ============================================================================

#[allow(
    dead_code,
    unreachable_pub,
    non_snake_case,
    unused_imports,
    unused_variables,
    clippy::all,
    clippy::redundant_closure_for_method_calls,
    clippy::used_underscore_binding,
    clippy::used_underscore_items
)]
mod io_adapter {
    use std::{future::Future, pin::Pin, sync::Arc};

    #[allow(unused_imports)]
    pub use bex_external_types::BexExternalAdt;
    pub use bex_heap::{BexValue, HeapPermitManager};
    pub use sys_types::{
        AsBexExternalValue, BexExternalValue, BexHeap, CallId, OpValue, SysOpContext, SysOpFn,
        SysOpResult, runtime_io::*,
    };

    use super::io::SysOps;

    include!(concat!(env!("OUT_DIR"), "/io_adapter.rs"));
}
pub use io_adapter::build_runtime_io;

// ============================================================================
// Prompt schema rendering + SAP parsing
// ============================================================================
// Relocated verbatim from the (now deleted) `sys_llm` crate, whose provider
// stack was replaced by native BAML client implementations. `sys_ops` was the
// only remaining caller of these two pieces.
// ============================================================================

mod json_defs;
pub mod output_format;

// ============================================================================
// `baml.future` — reading a running task's stack
// ============================================================================

/// Blanket impl: the engine answers `baml.future._task_stack` and
/// `_task_report` itself, since they need every task paused; a provider never
/// sees them.
impl<T> io::IoNamespaceFuture for T {
    fn _task_report(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        _future_id: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "task report".to_string(),
            message: "only the engine can read a task's stack".to_string(),
        })
    }

    fn _task_stack(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        _future_id: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<BexExternalValue>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "task report".to_string(),
            message: "only the engine can read a task's stack".to_string(),
        })
    }
}

// ============================================================================
// `baml.sync` — waiting for a contended `atomic` key or `Semaphore` slot
// ============================================================================

/// Blanket impl: the wait is the same on every host. Dropping the future
/// (the task was cancelled) withdraws the task from the lock's queue.
impl<T> io::IoNamespaceSync for T {
    fn _wait(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        ticket: io::owned::sync::Ticket,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        let waiter = ticket;
        SysOpOutput::async_op(async move {
            waiter.granted().await;
            Ok(())
        })
    }

    fn _wait_permit(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        permit: io::owned::sync::Permit,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::async_op(async move {
            permit.wait().await;
            Ok(())
        })
    }
}

mod schema {
    use std::collections::HashSet;

    use ::sys_types::SapTy;
    use baml_type::json_inhabit::{JsonInhabitance, JsonStatus};
    use sys_types::{JsonNaming, SysOpContext};

    use crate::json_defs::{ContextDefs, Reader, llm_shape};

    /// Whether a value of `ty` can hold media anywhere a model's JSON answer
    /// fills: in a union member, a list element, a map value, a class field
    /// that is not `@skip`, or behind a recursive alias. A `@skip` field is not
    /// in the JSON, so its value never comes from the model, and neither is a
    /// member with no JSON form, which `baml.json.schema` drops. Backs
    /// `ai.internal.reaches_media`.
    pub(super) fn reaches_media(ty: &SapTy, ctx: &SysOpContext) -> Result<bool, String> {
        fn walk(
            ty: &SapTy,
            ctx: &SysOpContext,
            analysis: &JsonInhabitance<::sys_types::DefKey>,
            seen: &mut HashSet<DefId>,
        ) -> bool {
            if analysis.status(ty) != JsonStatus::Json {
                return false;
            }
            if let Some(shape) = llm_shape(ctx, ty) {
                return seen.insert(DefId::Shaped(ty.clone())) && walk(shape, ctx, analysis, seen);
            }
            match ty {
                SapTy::Class(head, _) if class_media(ctx, head).is_some() => true,
                SapTy::Union(members) => members
                    .iter()
                    .any(|member| walk(member, ctx, analysis, seen)),
                SapTy::List(inner) | SapTy::Map { value: inner, .. } => {
                    walk(inner, ctx, analysis, seen)
                }
                SapTy::Tuple(elements) => elements
                    .iter()
                    .any(|element| walk(element, ctx, analysis, seen)),
                SapTy::Class(head, _) => {
                    if !seen.insert(DefId::Class(head.clone())) {
                        return false;
                    }
                    find_class_definition(ctx, head).is_some_and(|class_def| {
                        let sys_types::ClassDefinitionBody::Fields(fields) = &class_def.body else {
                            return false;
                        };
                        fields
                            .iter()
                            .filter(|field| !field.skip)
                            .any(|field| walk(&field.field_type, ctx, analysis, seen))
                    })
                }
                SapTy::TypeAlias(head) => {
                    if !seen.insert(DefId::Alias(head.clone())) {
                        return false;
                    }
                    find_type_alias_definition(ctx, head)
                        .is_some_and(|target| walk(target, ctx, analysis, seen))
                }
                _ => false,
            }
        }
        let defs = ContextDefs {
            ctx,
            reader: Reader::Schema,
        };
        let analysis = JsonInhabitance::of(ty, &defs, JsonNaming::Aliased).map_err(|e| e.error)?;
        Ok(walk(ty, ctx, &analysis, &mut HashSet::new()))
    }

    /// A class or recursive alias, or a type a model writes as its
    /// `sap.FromLlmOutput` shape, which a walk enters once.
    #[derive(Clone, PartialEq, Eq, Hash, Debug)]
    enum DefId {
        Class(::sys_types::DefKey),
        Alias(::sys_types::DefKey),
        Shaped(SapTy),
    }

    /// Look up a class definition by declaration identity.
    fn find_class_definition<'a>(
        ctx: &'a SysOpContext,
        head: &::sys_types::DefKey,
    ) -> Option<&'a sys_types::ClassDefinition> {
        ctx.class_definitions.get(head)
    }

    /// The media kind of the class `head`, if it implements `baml.media.Media`.
    fn class_media(ctx: &SysOpContext, head: &::sys_types::DefKey) -> Option<baml_type::MediaKind> {
        find_class_definition(ctx, head)?.media
    }

    /// Look up a recursive alias definition by declaration identity.
    fn find_type_alias_definition<'a>(
        ctx: &'a SysOpContext,
        head: &::sys_types::DefKey,
    ) -> Option<&'a SapTy> {
        ctx.type_alias_definitions.get(head)
    }
}

/// The `ai` package root has no free IO functions — its IO surface is the
/// `ai.Context` class methods (`IoClassAiContext`) — but the generated package
/// trait still requires the (method-only) namespace trait.
impl<T> io::IoNamespaceAi for T {}

// The `ai.internal` prompt-rendering sys-ops are pure (no platform IO), so
// both `DefaultIoOps` and `NativeSysOps` delegate their `IoNamespaceAiInternal`
// prompt methods to these shared implementations.

/// BEP-049 section 10 (M5b): the `ctx.output_format()` schema string.
pub fn render_output_format_op(
    return_type: &::sys_types::SapTy,
    ctx: &SysOpContext,
) -> SysOpOutput<String> {
    SysOpOutput::ok(crate::output_format::render_output_format(return_type, ctx))
}

/// `ai.internal.reaches_media`: whether a value of `t` can hold media anywhere.
pub fn reaches_media_op(t: &::sys_types::SapTy, ctx: &SysOpContext) -> SysOpOutput<bool> {
    match schema::reaches_media(t, ctx) {
        Ok(reaches) => SysOpOutput::ok(reaches),
        Err(message) => SysOpOutput::err(VmBamlError::Unsupported { message }),
    }
}

/// BEP-049 section 10 (M5b.2): build the opaque schema handle `Context._output_format`
/// carries; `output_format(...)` renders it with caller options.
pub fn build_output_format_op(
    return_type: &::sys_types::SapTy,
    ctx: &SysOpContext,
) -> SysOpOutput<io::owned::ai::OutputFormat> {
    let content = crate::output_format::build_output_format_content(return_type, ctx);
    SysOpOutput::ok(std::sync::Arc::new(content))
}

// ============================================================================
// IoSysOpsBuilder — Compose an io::SysOps table by overriding namespaces
// ============================================================================

/// Default provider for the IO pipeline. Prompt AST, output-format, and SAP
/// operations use the implementations above; unsupported platform operations
/// retain the generated defaults.
struct DefaultIoOps;

impl io::IoClassReflectPackage for DefaultIoOps {
    fn _compile(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _files: indexmap::IndexMap<String, String>,
        _packages: indexmap::IndexMap<String, io::owned::reflect::Package>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::reflect::CompileArtifact> {
        // BexEngine intercepts this operation and delegates to its injected
        // RuntimeCompiler before the provider table is consulted.
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "runtime-compiler".to_string(),
            message: "runtime compiler is not installed".to_string(),
        })
    }
}

impl io::IoNamespaceReflect for DefaultIoOps {}

impl io::IoNamespaceFs for DefaultIoOps {
    fn metadata(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::Metadata> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn rename(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _source: String,
        _destination: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn canonicalize(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn write_atomic(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _content: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn make_temp_dir(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _prefix: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn lock(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _timeout_ms: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::Lock> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn open(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _mode: BexExternalValue,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::File> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn exists(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<bool> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn remove(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn remove_dir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn remove_dir_all(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn size(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn read(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn write_bytes(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _content: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn read_dir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Vec<io::owned::fs::DirEntry>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn mkdir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _options: io::owned::fs::MkdirOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn chmod(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _mode: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "File permissions are not supported on this platform".to_string(),
        })
    }

    fn symlink(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _target: String,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Symbolic links are not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpResponse for DefaultIoOps {
    fn new(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _status_code: i64,
        _headers: indexmap::IndexMap<String, String>,
        _body: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn new_streaming(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _status_code: i64,
        _headers: indexmap::IndexMap<String, String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpTlsConfig for DefaultIoOps {
    fn _new(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _cert_pem: Vec<u8>,
        _key_pem: Vec<u8>,
        _allow_tls1_2: bool,
        _handshake_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::TlsConfig> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpServer for DefaultIoOps {
    fn bind(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Server> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _serve(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _state: io::owned::http::ServerState,
        _handler: bex_external_types::Handle,
        _websocket: bex_external_types::Handle,
        _run_websocket: bex_external_types::Handle,
        _tls_keys: Option<io::owned::http::TlsKeys>,
        _allow_tls1_2: bool,
        _tls_handshake_timeout_nanos: Arc<num_bigint::BigInt>,
        _allow_http1: bool,
        _allow_http2: bool,
        _max_body_size: i64,
        _max_connections: i64,
        _header_read_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceHttp for DefaultIoOps {
    fn _fetch(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _url: String,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _send(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _req: io::owned::http::Request,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _send_sse(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _req: io::owned::http::Request,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::SseStream> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceWs for DefaultIoOps {
    fn _connect(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _url: String,
        _headers: indexmap::IndexMap<String, String>,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::ws::WebSocket> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "websocket".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _accept_upgraded(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _conn: BexExternalValue,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::ws::WebSocket> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "websocket".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassNetTcpStream for DefaultIoOps {
    fn _connect(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::net::TcpStream> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "network".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassNetTcpListener for DefaultIoOps {
    fn bind(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::net::TcpListener> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "network".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassNetUdpSocket for DefaultIoOps {
    fn bind(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::net::UdpSocket> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "network".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceNet for DefaultIoOps {}

impl io::IoNamespaceEnv for DefaultIoOps {
    fn get(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _key: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "environment".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceIo for DefaultIoOps {
    fn input(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _prompt: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "stdio".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn print(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _s: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "stdio".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn eprint(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _s: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "stdio".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceSys for DefaultIoOps {
    fn host_info(
        &self,
        _: &Arc<BexHeap>,
        _: CallId,
        _: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::HostInfo> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "host information".into(),
            message: "Operation not supported on this platform".into(),
        })
    }

    fn current_dir(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn current_exe(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn home_dir(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn platform(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn host_target(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn collect_garbage(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        // The engine handles this intrinsic before consulting the platform IO
        // table. Returning success is the safe fallback for other runtimes.
        SysOpOutput::ok(())
    }

    fn _run(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _program: String,
        _args: Vec<String>,
        _options: io::owned::sys::ProcessOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::ProcessOutput> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _subprocess(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _program: String,
        _args: Vec<String>,
        _options: io::owned::sys::ProcessOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::Subprocess> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _shell(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _command: String,
        _options: io::owned::sys::ProcessOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::ProcessOutput> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _sleep(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _delay_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timer".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn pid(&self, _h: &Arc<BexHeap>, _c: CallId, _ctx: &SysOpContext) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process-id".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceGlob for DefaultIoOps {
    fn new(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _pattern: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::glob::Glob> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceHost for DefaultIoOps {
    fn _call_host_value(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _handle: BexExternalValue,
        _args: Vec<BexExternalValue>,
        _type_arg_0: ::sys_types::SapTy,
        _type_arg_1: ::sys_types::SapTy,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<BexExternalValue> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "host-callable".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassTimeInstant for DefaultIoOps {
    fn now(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::time::Instant> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "clock".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceTime for DefaultIoOps {
    fn system_timezone(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timezone-database".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _tz_offset_at(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _timezone: String,
        _at_ns: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<i64>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timezone-database".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _tz_to_instant(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _timezone: String,
        _civil_ns: Arc<num_bigint::BigInt>,
        _disambiguation: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<Arc<num_bigint::BigInt>>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timezone-database".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassRandomSystemRandom for DefaultIoOps {
    fn _random(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _bytes: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Vec<u8>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "randomness".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _random_int(&self, _h: &Arc<BexHeap>, _c: CallId, _ctx: &SysOpContext) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "randomness".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceRandom for DefaultIoOps {}

impl io::IoNamespaceAiInternal for DefaultIoOps {
    fn render_output_format(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        return_type: ::sys_types::SapTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        render_output_format_op(&return_type, ctx)
    }
    fn build_output_format(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        return_type: ::sys_types::SapTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::ai::OutputFormat> {
        build_output_format_op(&return_type, ctx)
    }
    fn reaches_media(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        t: ::sys_types::SapTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<bool> {
        reaches_media_op(&t, ctx)
    }
}

impl io::IoPackageBaml for DefaultIoOps {}

/// Builder for composing an [`io::SysOps`] table by overriding namespaces.
///
/// Starts with every operation panicking with `baml.panics.HostUnavailable`
/// (except LLM, which uses the blanket implementation), and allows selectively
/// overriding namespaces:
///
/// ```ignore
/// let ops = IoSysOpsBuilder::new()
///     .with_http_instance(Arc::new(my_http_impl))
///     .with_env_instance(Arc::new(my_env_impl))
///     .build();
/// ```
pub struct IoSysOpsBuilder {
    inner: io::SysOps,
}

impl IoSysOpsBuilder {
    /// Create a new builder with all operations defaulting to a
    /// `baml.panics.HostUnavailable` panic, except LLM ops which use the real
    /// blanket implementation.
    ///
    /// Every operation not overridden afterwards panics — including ones a
    /// host may never think about (`baml.time.Instant.now`, `random`, the
    /// per-class `fs::File`/`http::Response` readers). A host that wants a
    /// working platform with a few operations *intercepted* wants
    /// [`IoSysOpsBuilder::from_ops`] instead.
    pub fn new() -> Self {
        Self {
            inner: io::SysOps::from_impl(DefaultIoOps),
        }
    }

    /// Start from an existing table — typically `SysOps::native()` — and
    /// override individual namespaces on top of it.
    ///
    /// This is the right base for an *interposing* host (the playground
    /// intercepts HTTP, env and IO to route them through its UI, and wants
    /// the platform's real behavior for everything else): the set of
    /// operations it must not break is open-ended and grows with the
    /// standard library, so it cannot be enumerated at the call site.
    #[must_use]
    pub fn from_ops(ops: io::SysOps) -> Self {
        Self { inner: ops }
    }

    /// Consume the builder and return the composed [`io::SysOps`] table.
    pub fn build(self) -> io::SysOps {
        self.inner
    }

    /// Override the `env` namespace with a pre-built instance.
    #[must_use]
    pub fn with_env_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceEnv + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_env_get = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_env_get(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `io` namespace with a pre-built instance.
    #[must_use]
    pub fn with_io_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceIo + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_io_input = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_io_input(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_io_print = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_io_print(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_io_eprint = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_io_eprint(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `fs` namespace with a pre-built instance. A `fs.File`'s
    /// methods are its own: whichever instance opened it serves them.
    #[must_use]
    pub fn with_fs_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceFs + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_fs_metadata = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_metadata(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_rename = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_rename(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_canonicalize = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_canonicalize(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_write_atomic = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_write_atomic(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_make_temp_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_make_temp_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_lock = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_lock(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_open = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_open(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_exists = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_exists(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_remove = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_remove(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_size = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_size(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_read = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_read(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_write_bytes = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_write_bytes(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_read_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_read_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_mkdir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_mkdir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_chmod = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_chmod(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_symlink = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_symlink(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override only `baml.fs.read`, leaving every other filesystem operation unsupported.
    #[must_use]
    pub fn with_fs_read_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceFs + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_fs_read = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_read(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `glob` namespace with a pre-built instance. A `glob.Glob`'s
    /// methods are its own: whichever instance compiled it serves them.
    #[must_use]
    pub fn with_glob_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceGlob + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_glob_new = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_glob_new(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `http` namespace (the request, response-construction and
    /// server operations) with a pre-built instance.
    #[must_use]
    pub fn with_http_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceHttp + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_http__fetch = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__fetch(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http__send = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__send(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http__send_sse = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__send_sse(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_response_new = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_response_new(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_response_new_streaming = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_response_new_streaming(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_tlsconfig__new = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_tlsconfig__new(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_server_bind = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_server_bind(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_server__serve = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_server__serve(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the non-streaming HTTP client operations only.
    ///
    /// Installs `_fetch` and `_send` while leaving SSE, server, TLS, and
    /// response-construction slots unsupported. A response's body is its own:
    /// whichever instance sent the request serves its reads.
    #[must_use]
    pub fn with_http_fetch_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceHttp + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_http__fetch = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__fetch(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http__send = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__send(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `sys` namespace with a pre-built instance.
    #[allow(clippy::needless_pass_by_value)]
    #[must_use]
    pub fn with_sys_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceSys + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_sys_current_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_current_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_current_exe = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_current_exe(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_home_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_home_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_platform = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_platform(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_host_target = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_host_target(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_host_info = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_host_info(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__run = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__run(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__subprocess = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__subprocess(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__shell = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__shell(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__sleep = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__sleep(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_collect_garbage = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_collect_garbage(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_pid = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_pid(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `host` namespace (host-callable dispatch) with a pre-built instance.
    ///
    /// Only the WASM bridge uses this builder method: it composes its `SysOps`
    /// here and injects its JS dispatch impl explicitly, wiring the
    /// [`io::IoNamespaceHost::_call_host_value`] sysop to a bridge-specific
    /// dispatch implementation that fires the host-language callable. The
    /// native bridges (Python, Node, Go) instead wire dispatch through
    /// `sys_native::NativeSysOps` (passed to [`SysOps::from_impl`]) and never
    /// call this method.
    #[must_use]
    pub fn with_host_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceHost + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_host__call_host_value = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_host__call_host_value(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `time` namespace (`Instant.now`) with a pre-built instance.
    #[must_use]
    pub fn with_time_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceTime + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_time_instant_now = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_time_instant_now(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    /// Override the `random` namespace (`SystemRandom.random` / `random_int`)
    /// with a pre-built instance.
    #[must_use]
    pub fn with_random_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceRandom + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_random_systemrandom__random = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_random_systemrandom__random(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_random_systemrandom__random_int = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_random_systemrandom__random_int(heap, permit, args, ctx, call_id)
            })
        };
        self
    }
}

impl Default for IoSysOpsBuilder {
    fn default() -> Self {
        Self::new()
    }
}

use ::bex_heap::{BexExternalValue, BexHeap};
use ::std::sync::Arc;
// Re-export io::SysOps as the primary SysOps type.
use ::sys_types::{CallId, SysOpContext, SysOpOutput, VmBamlError, VmPanic};
pub use io::SysOps;

/// Builder for composing a [`SysOps`] table by overriding namespaces.
///
/// Starts with the built-in prompt/SAP implementations and otherwise panics
/// with `baml.panics.HostUnavailable`, then allows selectively overriding
/// namespaces.
pub type SysOpsBuilder = IoSysOpsBuilder;

impl io::IoNamespacePath for DefaultIoOps {
    fn join(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _parts: Vec<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn parent(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn is_absolute(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<bool> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn _absolute(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _base: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
}

impl io::IoNamespaceArchive for DefaultIoOps {
    fn entries(
        &self,
        _: &Arc<BexHeap>,
        _: CallId,
        _: Vec<u8>,
        _: BexExternalValue,
        _: &SysOpContext,
    ) -> SysOpOutput<Vec<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "archive".into(),
            message: "Operation not supported on this platform".into(),
        })
    }

    fn extract(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _data: Vec<u8>,
        _format: BexExternalValue,
        _destination: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "archive".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn read_file(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _data: Vec<u8>,
        _format: BexExternalValue,
        _name: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Vec<u8>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "archive".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use bex_heap::HeapPermit;
    use bex_vm_types::SysOp;

    use super::*;

    fn test_heap() -> Arc<BexHeap> {
        BexHeap::new(vec![])
    }

    fn test_ctx() -> SysOpContext {
        SysOpContext::empty()
    }

    async fn test_permit() -> bex_heap::ActiveHeapPermit<()> {
        bex_heap::HeapPermitManager::new()
            .new_permit(())
            .await
            .acquire()
            .await
    }

    #[tokio::test]
    async fn test_host_unavailable_returns_panic() {
        use bex_vm_types::errors::{VmPanic, VmRustFnError};
        use sys_types::SysOpResult;

        let heap = test_heap();
        let ctx = test_ctx();
        let op = SysOps::host_unavailable(SysOp::BamlSysShell);
        let permit = test_permit().await;
        let result = op(&heap, permit.proof(), vec![], &ctx, CallId::next());
        match result {
            SysOpResult::Ready(Err(e)) => {
                assert!(matches!(
                    e.payload,
                    sys_types::OpErrorPayload::Vm(VmRustFnError::Panic(
                        VmPanic::HostUnavailable { .. }
                    ))
                ));
                assert_eq!(e.fn_name, SysOp::BamlSysShell);
            }
            _ => panic!("Expected HostUnavailable panic"),
        }
    }

    #[tokio::test]
    async fn test_all_host_unavailable() {
        use bex_vm_types::errors::{VmPanic, VmRustFnError};
        use sys_types::{OpError, SysOpResult};

        let heap = test_heap();
        let ctx = test_ctx();
        let ops = SysOps::all_host_unavailable();
        let permit = test_permit().await;

        // Test fs_open panics with HostUnavailable
        let result = (ops.baml_fs_open)(&heap, permit.proof(), vec![], &ctx, CallId::next());
        assert!(matches!(
            result,
            SysOpResult::Ready(Err(OpError {
                fn_name: SysOp::BamlFsOpen,
                payload: sys_types::OpErrorPayload::Vm(VmRustFnError::Panic(
                    VmPanic::HostUnavailable { .. }
                )),
            }))
        ));

        // Test shell panics with HostUnavailable
        let result = (ops.baml_sys__shell)(&heap, permit.proof(), vec![], &ctx, CallId::next());
        assert!(matches!(
            result,
            SysOpResult::Ready(Err(OpError {
                fn_name: SysOp::BamlSysShell,
                payload: sys_types::OpErrorPayload::Vm(VmRustFnError::Panic(
                    VmPanic::HostUnavailable { .. }
                )),
            }))
        ));
    }

    #[tokio::test]
    async fn test_sys_ops_get() {
        use sys_types::SysOpResult;

        let ops = SysOps::all_host_unavailable();
        let heap = test_heap();
        let ctx = test_ctx();
        let permit = test_permit().await;

        // Test that get() returns the correct function pointer
        let fn_ptr = ops.get(SysOp::BamlFsOpen);
        let result = fn_ptr(&heap, permit.proof(), vec![], &ctx, CallId::next());
        assert!(matches!(result, SysOpResult::Ready(Err(_))));
    }
}
