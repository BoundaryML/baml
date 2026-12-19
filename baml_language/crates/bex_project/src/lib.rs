//! Reusable compile-and-run runtime for BAML programs.
//!
//! Three traits define the API:
//! - **`Bex`**: core run API (`call_function`). Implemented by `Arc<BexEngine>`.
//! - **`BexRuntime`**: holds DB, `update_source`, `function_names`, `engine_is_current`, `diagnostics`.
//! - **`BexWithLsp`**: LSP capabilities on top of `BexRuntime` (requires `lsp` feature).
//!
//! Two public constructors:
//! - [`new`] — compile source files and return `Arc<dyn Bex>`.
use std::{collections::HashMap, sync::Arc};

pub use bex::{Bex, BexRunResult};
// The engine type itself, and the compiled program it is built from, for
// hosts that manage engine lifecycles (the LSP server's and the browser's
// playground runtimes): the blessed seam stays this crate rather than a
// direct `bex_engine`/`bex_vm_types` dependency.
pub use bex_engine::BexCallResult;
#[cfg(not(target_arch = "wasm32"))]
pub use bex_engine::HostCapture;
#[cfg(target_arch = "wasm32")]
pub use bex_engine::configure_workerd_runtime;
pub use bex_engine::{
    BexCallArg, BexEngine, CANCELLED_PANIC_CLASS, EngineError, FunctionCallContext,
    FunctionCallContextBuilder, InheritedInvocationState, InvocationCapture, UnhandledSpawnError,
    UnhandledSpawnErrorHandler, is_cancelled_engine_error,
    logger::{LogLevel, TraceLogDrainReport, TraceLogMetadata, TraceLogger},
};
#[cfg(not(target_arch = "wasm32"))]
pub use bex_engine::{
    CallbackHostInvocation, HostCallSite, HostDefinition, HostInvocation, capture_callback_inputs,
};
pub use bex_external_types::{
    AnnotationTy, BexExternalAdt, BexExternalValue, Bounded, CancelTokenCapability,
    ConcreteMediaKind, Handle, HostCallCompletion, HostException, HostKey, HostOutcome,
    HostReleaseFn, HostValueArc, HostValueKind, MediaKind, RuntimeTy, TaggedHeapHandleKind,
    TraceControl, WeakHeapRef, WireFunctionParamTy, WireHead, WireTy, host_release_dispatch,
    runtime_ty_structurally_equal, selected_arm_equal,
};
pub use bex_vm_types::{
    BexRustData, HeapPtr, MediaContent, MediaValue, Meter, Program, PromptAst, PromptAstSimple,
    RetainedBytes, RustDataArc, RustPayload, TestRustData,
    trace::{HostMarker, ReservedSpanData, TraceOptionsData},
};
use indexmap::IndexMap;
pub use sys_ops::SysOps;
pub use sys_types::{CallId, CancellationToken};
use thiserror::Error;

mod bex;
pub mod build;
mod fs;
pub mod hotswap_fingerprint;
mod precompiled_stdlib;
mod precompiled_stdlib_config;
mod runtime_compile;

pub fn runtime_compiler() -> Arc<dyn bex_engine::RuntimeCompiler> {
    runtime_compile::runtime_compiler()
}

pub struct BexArgs {
    /// Required values keyed by their type-level names and kept in declared order.
    pub required: IndexMap<String, BexExternalValue>,
    /// Supplied optional values keyed by their type-level parameter names.
    pub optional: IndexMap<String, BexExternalValue>,
}

impl From<HashMap<&str, BexExternalValue>> for BexArgs {
    fn from(m: HashMap<&str, BexExternalValue>) -> Self {
        Self {
            required: m.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            optional: IndexMap::new(),
        }
    }
}

impl From<HashMap<String, BexExternalValue>> for BexArgs {
    fn from(m: HashMap<String, BexExternalValue>) -> Self {
        Self {
            required: m.into_iter().collect(),
            optional: IndexMap::new(),
        }
    }
}

impl From<IndexMap<String, BexExternalValue>> for BexArgs {
    fn from(required: IndexMap<String, BexExternalValue>) -> Self {
        Self {
            required,
            optional: IndexMap::new(),
        }
    }
}

/// Errors that can occur during runtime operations.
#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("{0}")]
    Other(String),

    #[error("Invalid argument: {name}")]
    InvalidArgument { name: String },

    #[error("{message}")]
    Compilation { message: String },

    #[error("{0}")]
    Engine(#[from] bex_engine::EngineError),

    #[error("Failed to convert result to owned value: {0}")]
    Access(#[from] bex_heap::AccessError),
}

/// True iff `err` wraps an engine cancellation panic.
///
/// Centralizes the cancellation-classification logic that bridges and the
/// LSP server need to distinguish cancellation from other runtime errors.
pub fn is_cancelled_runtime_error(err: &RuntimeError) -> bool {
    matches!(err, RuntimeError::Engine(e) if is_cancelled_engine_error(e))
}

/// Compile a BAML project from in-memory sources and initialize a runtime.
///
/// `files` are the project's `.baml` sources keyed by the path the host
/// spelled (relative to `root_path` or absolute), optionally including the root
/// `baml.toml` for shared package metadata; the embedded stdlib is
/// compiled from source alongside them. Compile errors surface as
/// [`RuntimeError::Compilation`] listing every diagnostic.
///
/// Keep pass-by-value so the returned `Arc<impl Bex>` does not capture caller
/// locals; taking `&VfsPath` / `&HashMap` would require returning a value that
/// references them.
#[allow(clippy::needless_pass_by_value)]
pub fn new(
    root_path: vfs::VfsPath,
    sys_ops: SysOps,
    files: std::collections::HashMap<crate::fs::FsPath, String>,
) -> Result<Arc<impl Bex>, RuntimeError> {
    let engine = prepare(root_path, sys_ops, files)?.build()?;
    engine.set_unhandled_spawn_error_handler(Some(Arc::new(|error| {
        let cancelled = error.cancelled;
        let error = error.into_engine_error();
        if cancelled {
            log::warn!("cancelled spawned task failed: {error}");
        } else {
            log::error!("unhandled spawned task failed: {error}");
        }
    })));
    Ok(engine)
}

/// A validated program whose engine and package initializers have not run yet.
pub struct PreparedRuntime {
    program: Program,
    sys_ops: SysOps,
    artifact_telemetry: Option<btel_settings::artifact::ArtifactTelemetry>,
}

impl PreparedRuntime {
    #[must_use]
    pub fn with_artifact_telemetry(
        mut self,
        policy: btel_settings::artifact::ArtifactTelemetry,
    ) -> Self {
        self.artifact_telemetry = Some(policy);
        self
    }

    pub fn build(self) -> Result<Arc<BexEngine>, RuntimeError> {
        if let Some(policy) = self.artifact_telemetry {
            #[cfg(not(target_arch = "wasm32"))]
            let recording = bex_engine::TelemetryRecording::from_artifact(&policy)?
                .with_host("bridge")
                .preferring_cwd_project();
            let config = bex_engine::EngineConfig {
                runtime_compiler: Some(runtime_compiler()),
                artifact_telemetry: Some(policy),
                #[cfg(not(target_arch = "wasm32"))]
                recording: Some(recording),
                ..Default::default()
            };
            return Ok(Arc::new(BexEngine::new_with_config(
                self.program,
                Arc::new(self.sys_ops),
                Vec::new(),
                config,
            )?));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(recording) = bex_engine::TelemetryRecording::from_boundary_env()
            .map(bex_engine::TelemetryRecording::preferring_cwd_project)
        {
            let engine = BexEngine::new_with_telemetry_recording(
                self.program,
                Arc::new(self.sys_ops),
                Vec::new(),
                Some(runtime_compiler()),
                btel_settings::clock::DEFAULT_MODE,
                recording,
            )?;
            return Ok(Arc::new(engine));
        }
        let engine = BexEngine::new_with_runtime_compiler(
            self.program,
            Arc::new(self.sys_ops),
            Vec::new(),
            runtime_compiler(),
        )?;
        Ok(Arc::new(engine))
    }
}

/// Compile and validate sources without executing package initializers.
pub fn prepare(
    root_path: vfs::VfsPath,
    sys_ops: SysOps,
    files: std::collections::HashMap<crate::fs::FsPath, String>,
) -> Result<PreparedRuntime, RuntimeError> {
    prepare_with_source_metadata(root_path, sys_ops, files, |_, _| Ok(()))
        .map(|(runtime, ())| runtime)
}

/// Prepare a source runtime and read host metadata from the same checked project.
#[allow(clippy::needless_pass_by_value)]
pub fn prepare_with_source_metadata<T>(
    root_path: vfs::VfsPath,
    sys_ops: SysOps,
    files: std::collections::HashMap<crate::fs::FsPath, String>,
    read_metadata: impl FnOnce(
        &baml_db::ProjectDatabase,
        baml_db::SourceRoot,
    ) -> Result<T, RuntimeError>,
) -> Result<(PreparedRuntime, T), RuntimeError> {
    let manifest_path =
        root_path
            .join("baml.toml")
            .map_err(|error| RuntimeError::InvalidArgument {
                name: format!("root path: {error}"),
            })?;
    let is_manifest = |path: &crate::fs::FsPath| {
        let relative = path.as_path().strip_prefix(".").unwrap_or(path.as_path());
        relative == std::path::Path::new("baml.toml")
            || path.as_path() == std::path::Path::new(manifest_path.as_str())
    };
    let mut manifests = files.iter().filter(|(path, _)| is_manifest(path));
    let manifest = manifests.next();
    if manifests.next().is_some() {
        return Err(RuntimeError::InvalidArgument {
            name: "baml.toml supplied with both relative and absolute paths".to_owned(),
        });
    }
    let claim = manifest
        .map(|(_, text)| baml_db::manifest::parse(text))
        .transpose()
        .map_err(|error| RuntimeError::InvalidArgument {
            name: format!("baml.toml: {error}"),
        })?
        .map(|manifest| baml_db::manifest::package_claim(&manifest))
        .unwrap_or_default();
    let mut db = baml_db::ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(baml_db::SourceRootSpec::new(
            // A virtual filesystem spells its own root as nothing, and the
            // files in it from `/`.
            match root_path.as_str() {
                "" => "/",
                path => path,
            },
            baml_base::SourceRootKind::Workspace,
        ))
        .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
    db.set_package_claim(root, claim);
    db.add_or_update_files_in(
        root,
        files
            .iter()
            .filter(|(path, _)| !is_manifest(path))
            .map(|(path, text)| (path.as_path(), text.as_str())),
    )
    .map_err(|error| RuntimeError::InvalidArgument {
        name: error.to_string(),
    })?;

    let diagnostics = baml_db::ProjectDiagnostics::collect(&db);
    let world = baml_db::CheckedWorld::check(&diagnostics, root).map_err(|refused| {
        let source_files = baml_compiler2_hir::compiler2_all_files(&db);
        let sources = source_files
            .iter()
            .map(|file| (file.file_id(&db), file.text(&db).clone()))
            .collect();
        let file_paths = source_files
            .iter()
            .map(|file| (file.file_id(&db), db.file_location(*file).to_path_buf()))
            .collect();
        RuntimeError::Compilation {
            message: baml_compiler_diagnostics::render::render_diagnostics(
                refused.errors(),
                &sources,
                &file_paths,
                &baml_compiler_diagnostics::render::RenderConfig::agent(),
            ),
        }
    })?;
    let program = world
        .compile(baml_compiler2_emit::OptLevel::Two)
        .map_err(|e| RuntimeError::Compilation {
            message: e.to_string(),
        })?;

    let metadata = read_metadata(&db, root)?;
    let runtime = PreparedRuntime {
        program,
        sys_ops,
        artifact_telemetry: None,
    };
    Ok((runtime, metadata))
}

/// Initialize a runtime from a versioned BAML program artifact rather than
/// from source files. Mirrors [`new`] but skips compilation, validating and
/// decoding the program before instantiating the engine directly.
///
/// This is the blessed seam for running pre-packed bytecode: bridge crates call
/// it instead of reaching into `bex_engine` / `bex_vm_types` themselves.
#[allow(clippy::needless_pass_by_value)]
pub fn new_from_bytecode(bytecode: &[u8], sys_ops: SysOps) -> Result<Arc<dyn Bex>, RuntimeError> {
    Ok(prepare_from_bytecode(bytecode, sys_ops)?.build()?)
}

/// Validate and decode a program artifact without executing package initializers.
/// Runtime telemetry settings apply unless the caller attaches an artifact policy.
pub fn prepare_from_bytecode(
    bytecode: &[u8],
    sys_ops: SysOps,
) -> Result<PreparedRuntime, RuntimeError> {
    let program: bex_vm_types::Program =
        baml_artifact::decode(baml_artifact::ArtifactKind::Program, bytecode).map_err(|e| {
            RuntimeError::Compilation {
                message: format!("Failed to deserialize BAML bytecode: {e}"),
            }
        })?;
    Ok(PreparedRuntime {
        program,
        sys_ops,
        artifact_telemetry: None,
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod bytecode_artifact_tests {
    use sys_native::SysOpsExt as _;

    use super::*;

    #[test]
    fn source_runtime_reads_the_shared_root_manifest() {
        let root = vfs::VfsPath::new(vfs::MemoryFS::new())
            .join("project")
            .unwrap();
        for path in ["baml.toml", "./baml.toml", "/project/baml.toml"] {
            let mut files = HashMap::from([
                (
                    FsPath::from_str("main.baml".to_owned()),
                    "function main() -> int { 7 }".to_owned(),
                ),
                (
                    FsPath::from_str(path.to_owned()),
                    "[package]\nname = 'app'\nversion = '  1.2.3-beta.4+build.5  '".to_owned(),
                ),
            ]);
            let prepared = prepare(root.clone(), sys_ops::SysOps::native(), files.clone()).unwrap();
            assert_eq!(
                prepared.program.packages[prepared.program.root as usize]
                    .metadata
                    .as_ref()
                    .unwrap()
                    .claimed
                    .version
                    .as_deref(),
                Some("1.2.3-beta.4+build.5")
            );
            files
                .get_mut(&FsPath::from_str(path.to_owned()))
                .unwrap()
                .push_str("invalid");
            assert!(matches!(
                prepare(root.clone(), sys_ops::SysOps::native(), files),
                Err(RuntimeError::InvalidArgument { .. })
            ));
        }
        for path in ["./baml.toml", "/project/baml.toml"] {
            let files = HashMap::from([
                (FsPath::from_str("baml.toml".to_owned()), String::new()),
                (FsPath::from_str(path.to_owned()), String::new()),
            ]);
            assert!(matches!(
                prepare(root.clone(), sys_ops::SysOps::native(), files),
                Err(RuntimeError::InvalidArgument { .. })
            ));
        }
        let prepared = prepare(
            vfs::VfsPath::new(vfs::MemoryFS::new()),
            sys_ops::SysOps::native(),
            HashMap::from([
                (
                    FsPath::from_str("/main.baml".to_owned()),
                    "function main() -> int { 7 }".to_owned(),
                ),
                (
                    FsPath::from_str("/baml.toml".to_owned()),
                    "[package]\nversion = '4.5.6'".to_owned(),
                ),
            ]),
        )
        .unwrap();
        assert_eq!(
            prepared.program.packages[prepared.program.root as usize]
                .metadata
                .as_ref()
                .unwrap()
                .claimed
                .version
                .as_deref(),
            Some("4.5.6")
        );
    }

    #[test]
    fn bytecode_without_artifact_policy_uses_source_runtime_defaults() {
        const CHILD: &str = "BAML_BYTECODE_POLICY_TEST";
        if std::env::var_os(CHILD).is_none() {
            let home = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "bytecode_artifact_tests::bytecode_without_artifact_policy_uses_source_runtime_defaults", "--nocapture"])
                .current_dir(home.path())
                .env(CHILD, "1")
                .env("HOME", home.path())
                .env("BAML_HOME", home.path())
                .env("BAML_TELEMETRY", "off")
                .env("BOUNDARY_API_KEY", "local")
                .env("BOUNDARY_API_URL", "not a URL")
                .env_remove("BOUNDARY_PROJECT")
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let source = prepare(
            vfs::VfsPath::new(vfs::MemoryFS::new()),
            sys_ops::SysOps::native(),
            HashMap::from([(
                FsPath::from_str("/p/a.baml".to_string()),
                "function main() -> int { 7 }".to_string(),
            )]),
        )
        .unwrap();
        let bytecode =
            baml_artifact::encode(baml_artifact::ArtifactKind::Program, &source.program).unwrap();
        // Both paths honor the caller's explicit telemetry-off setting.
        for engine in [
            source.build().unwrap(),
            prepare_from_bytecode(&bytecode, sys_ops::SysOps::native())
                .unwrap()
                .build()
                .unwrap(),
        ] {
            assert_eq!(engine.telemetry_recording_id(), None);
        }
        // Legacy unbound policies also honor the standard off-only veto.
        let artifact = prepare_from_bytecode(&bytecode, sys_ops::SysOps::native())
            .unwrap()
            .with_artifact_telemetry(btel_settings::artifact::ArtifactTelemetry::default())
            .build()
            .unwrap();
        assert_eq!(artifact.telemetry_recording_id(), None);
    }

    #[test]
    fn preparation_defers_package_execution_but_eager_constructors_do_not() {
        let root = vfs::VfsPath::new(vfs::MemoryFS::new());
        let files = HashMap::from([(
            FsPath::from_str("/p/a.baml".to_string()),
            r#"
const StartupClient = openai.ResponsesClient.new(model = fail_startup());

function fail_startup() -> string {
    baml.sys.panic("package initializer failed")
}
"#
            .to_string(),
        )]);
        let prepared = prepare(root.clone(), sys_ops::SysOps::native(), files.clone()).unwrap();
        let bytecode =
            baml_artifact::encode(baml_artifact::ArtifactKind::Program, &prepared.program).unwrap();
        let decoded = prepare_from_bytecode(&bytecode, sys_ops::SysOps::native()).unwrap();

        for result in [prepared.build(), decoded.build()] {
            assert!(matches!(
                result,
                Err(RuntimeError::Engine(EngineError::InitFailed(_)))
            ));
        }
        assert!(matches!(
            new(root, sys_ops::SysOps::native(), files),
            Err(RuntimeError::Engine(EngineError::InitFailed(_)))
        ));
        assert!(matches!(
            new_from_bytecode(&bytecode, sys_ops::SysOps::native()),
            Err(RuntimeError::Engine(EngineError::InitFailed(_)))
        ));
    }

    #[test]
    fn a_source_is_named_within_its_root_or_refused() {
        let prepare_at = |path: &str| {
            prepare(
                vfs::VfsPath::new(vfs::MemoryFS::new())
                    .join("project")
                    .unwrap(),
                sys_ops::SysOps::native(),
                HashMap::from([(
                    FsPath::from_str(path.to_owned()),
                    "function main() -> int { 7 }".to_owned(),
                )]),
            )
        };
        let program = |path: &str| {
            let prepared = prepare_at(path).unwrap_or_else(|error| panic!("{path}: {error}"));
            baml_artifact::encode(baml_artifact::ArtifactKind::Program, &prepared.program).unwrap()
        };
        // One file of one package, however the host names it.
        let named = program("main.baml");
        assert_eq!(program("./main.baml"), named);
        assert_eq!(program("/project/main.baml"), named);
        for path in ["/elsewhere/main.baml", "../main.baml"] {
            assert!(
                matches!(prepare_at(path), Err(RuntimeError::InvalidArgument { .. })),
                "{path}"
            );
        }
    }

    #[test]
    fn synchronous_build_returns_rendered_source_diagnostics() {
        let root = vfs::VfsPath::new(vfs::MemoryFS::new());
        let files = HashMap::from([(
            FsPath::from_str("/p/a.baml".to_string()),
            "function main() -> int { nope( }".to_string(),
        )]);

        let error = match new(root, sys_ops::SysOps::native(), files) {
            Ok(_) => panic!("invalid source unexpectedly compiled"),
            Err(error) => error.to_string(),
        };

        assert!(error.contains("a.baml:1:"), "{error}");
        assert!(error.contains("error[E"), "{error}");
        assert!(error.contains("unexpected token"), "{error}");
        assert!(!error.contains("Bex is outdated"), "{error}");
    }

    #[test]
    fn rejects_format_skew_before_decoding_the_program() {
        let bytecode = baml_artifact::encode_with_format_for_test(
            baml_artifact::FORMAT_VERSION + 1,
            baml_artifact::ArtifactKind::Program,
            &7_u32,
        )
        .unwrap();

        let Err(error) = new_from_bytecode(&bytecode, sys_ops::SysOps::native()) else {
            panic!("format-skewed bytecode must fail");
        };
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to deserialize BAML bytecode: generated bytecode: toolchain {} / format {}; this runtime: {} / format {} — regenerate baml_sdk and rebuild the bridge from the same commit",
                baml_artifact::BUILD_FINGERPRINT,
                baml_artifact::FORMAT_VERSION + 1,
                baml_artifact::BUILD_FINGERPRINT,
                baml_artifact::FORMAT_VERSION,
            )
        );
    }
}

pub use fs::FsPath;
