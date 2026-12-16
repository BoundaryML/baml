//! BEP-092 Rust native workspace, bindings, glue, and scaffold code generator.
//!
//! Pure, Salsa-free generator that consumes a package's `.bcu` ([`BcuModule`])
//! and its dependencies' `.bmeta`s ([`BcuMeta`]), builds a resolved
//! [`RustWorkspacePlan`], and produces the complete `baml_native/` Cargo workspace:
//!
//! - `Cargo.toml` — always a Cargo workspace (`members = ["crates/*", "generated/*"]`)
//! - `generated/DO_NOT_EDIT`
//! - `generated/common_bindings/` (`baml_common_bindings_<pkg>`) — shared types,
//!   enums, `C::Instance`, `C::Owned`, `Panic<'s>`, `OwnedPanic`, `OwnedThrow`,
//!   `GcThrow`, and imported dependency types from `dep_metas`
//! - `generated/bindings_<crate>/` (`baml_bindings_<pkg>_<crate>`) — Option-1
//!   merged re-exports of `common_bindings` + `<crate>`'s `Rust` traits and
//!   per-function error enums
//! - `generated/glue_<crate>/` (`baml_glue_<pkg>_<crate>`, `rlib`) —
//!   `#[unsafe(no_mangle)] pub extern "C"` shims invoking the trait methods
//! - `crates/<crate>/` (`baml_native_<pkg>_<crate>`) — non-destructive scaffolds
//!   with panicking `todo!()` bodies

mod emit_bindings;
mod emit_common;
mod emit_glue;
mod emit_scaffold;
mod ident;
pub mod package;
pub mod plan;
mod sync;
mod ty_render;
pub mod umbrella;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use baml_bcu::{BcuMeta, BcuModule};
pub use plan::{
    CallMode, CratePlan, DEFAULT_CRATE_NAME, ErrorVariantPlan, PanicVariantPlan, PlannedLiteral,
    PlannedParam, PlannedRustFn, PlannedTy, PlannedTypeDef, RustWorkspacePlan, ThrowsPlan,
    TraitOwner, TraitPlan, TypePath, build_plan,
};
pub use sync::sync_workspace_to_disk;
pub use umbrella::{
    GeneratedUmbrellaCrate, UmbrellaCrateSpec, UmbrellaDep, generate_umbrella_crate,
    render_umbrella_crate, write_file_if_changed_atomic,
};

/// How generated `Cargo.toml` manifests depend on `baml_native_rt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeDepSpec {
    /// Local path (absolute or relative to the `baml_native/` root).
    Path(PathBuf),
    /// Portable SDK symlink mode: [`sync_workspace_to_disk`] maintains
    /// `generated/.sdk -> <sdk_crates_dir>` and generated manifests depend on
    /// `../.sdk/baml_native_rt` so `Cargo.lock` stays machine-independent.
    SdkSymlink(PathBuf),
    /// Published crates.io version requirement (e.g. `"0.1"`).
    Version(String),
}

impl RuntimeDepSpec {
    /// The value for a `[dependencies]` line, with `features` turned on.
    pub(crate) fn to_dependency(&self, features: &[&str]) -> String {
        let source = match self {
            Self::Path(path) | Self::SdkSymlink(path) => {
                format!("path = \"{}\"", path.display()).replace('\\', "/")
            }
            Self::Version(version) => format!("version = \"{version}\""),
        };
        format!("{{ {source}, features = {features:?} }}")
    }

    pub(crate) fn to_toml_value(&self, rel_to_native_root: &str) -> String {
        match self {
            Self::Path(path) => {
                let effective = if path.is_absolute() {
                    path.display().to_string()
                } else {
                    format!("{rel_to_native_root}{}", path.display())
                };
                // Normalize Windows backslashes in TOML strings.
                let escaped = effective.replace('\\', "/");
                format!("{{ path = \"{escaped}\" }}")
            }
            Self::SdkSymlink(_) => "{ path = \"../.sdk/baml_native_rt\" }".to_string(),
            Self::Version(ver) => format!("\"{ver}\""),
        }
    }
}

/// Configuration controlling BEP-092 workspace code generation.
#[derive(Debug, Clone)]
pub struct CodegenOptions {
    /// How generated crates depend on `baml_native_rt`.
    pub runtime_dep: RuntimeDepSpec,
    /// Crate targets satisfied externally (e.g. `"baml_runtime"` satisfied by `bex2_runtime`)
    /// rather than emitted into `generated/bindings_<crate>/`, `glue_<crate>/`, and `crates/<crate>/`.
    pub external_crates: BTreeSet<String>,
    /// Whether to emit `crates/<crate>/` scaffold files (panicking `todo!()` stubs).
    pub emit_scaffolds: bool,
    /// When `true`, `rust function`s without `//rust:allow_object_writes` whose signatures use non-owned types
    /// (such as `unknown`, generic `T`, or another `rust class`) automatically promote to GC mode
    /// instead of returning [`CodegenError::RequiresGcDirective`].
    pub implicit_gc_fallback: bool,
    /// Built-in language prelude identity when generating Rust glue for a
    /// stdlib package (`baml`, `ai`, `reflect`, `testing`, …). `None` for all
    /// ordinary packages (even if an ordinary package's name happens to match
    /// a language package manifest name), matching `baml_cranelift`.
    pub lang_package: Option<baml_base::LangPackage>,
}

impl CodegenOptions {
    /// Creates a [`CodegenOptions`] with an explicit [`RuntimeDepSpec`] (`NB-77`).
    pub fn with_runtime_dep(runtime_dep: RuntimeDepSpec) -> Self {
        Self {
            runtime_dep,
            external_crates: BTreeSet::new(),
            emit_scaffolds: true,
            implicit_gc_fallback: false,
            lang_package: None,
        }
    }

    /// Creates a [`CodegenOptions`] using a portable `generated/.sdk` symlink
    /// pointing at `sdk_crates_dir` (which contains `baml_native_rt/`).
    pub fn with_sdk_symlink(sdk_crates_dir: PathBuf) -> Self {
        Self::with_runtime_dep(RuntimeDepSpec::SdkSymlink(sdk_crates_dir))
    }
}

/// Complete, deterministic in-memory output of BEP-092 workspace codegen.
///
/// All paths are relative to the package's `baml_native/` directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedWorkspace {
    /// `Cargo.toml` at `baml_native/Cargo.toml` (written only if absent).
    pub workspace_manifest: String,
    /// `.gitignore` at `baml_native/.gitignore` (written only if absent).
    pub gitignore: String,
    /// Optional target directory for the compiler-managed `generated/.sdk` symlink.
    pub sdk_crates_dir: Option<PathBuf>,
    /// Compiler-owned files under `generated/**` (regenerated on diff; stale files pruned).
    pub generated_files: BTreeMap<PathBuf, String>,
    /// Author-owned scaffolds under `crates/**` (written only if absent; never overwritten).
    pub scaffold_files: BTreeMap<PathBuf, String>,
}

/// Summary returned by [`sync_workspace_to_disk`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub written: Vec<PathBuf>,
    pub unchanged: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    pub scaffolded: Vec<PathBuf>,
}

/// Errors produced during BEP-092 workspace planning or code generation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CodegenError {
    #[error(
        "dependency metadata count mismatch: bcu declares {expected} dependencies, got {actual}"
    )]
    DepMetaCountMismatch { expected: usize, actual: usize },

    #[error("rust function `{func}` is missing RuntimeSignature in BcuModule")]
    MissingSignature { func: String },

    #[error("method `{method}` references an unknown or non-class local TypeDefId")]
    UnknownMethodOwner { method: String },

    #[error("rust function `{fn_path}` requires `//rust:allow_object_writes`: {reason}")]
    RequiresGcDirective { fn_path: String, reason: String },
}

/// Generate the complete `baml_native/` workspace in memory from a package's
/// `.bcu` and its dependency `.bmeta`s.
///
/// `dep_metas` must be parallel to `bcu.dependencies` (`DepSlot(k)` -> `dep_metas[k - 1]`).
pub fn generate_workspace(
    pkg_name: &str,
    bcu: &BcuModule,
    dep_metas: &[&BcuMeta],
    opts: &CodegenOptions,
) -> Result<GeneratedWorkspace, CodegenError> {
    let plan = build_plan(pkg_name, bcu, dep_metas, opts)?;
    Ok(emit_workspace_from_plan(&plan, opts))
}

/// Render a pre-built [`RustWorkspacePlan`] into a [`GeneratedWorkspace`].
pub fn emit_workspace_from_plan(
    plan: &RustWorkspacePlan,
    opts: &CodegenOptions,
) -> GeneratedWorkspace {
    let workspace_manifest = emit_scaffold::emit_workspace_cargo_toml(plan);
    let mut generated_files = BTreeMap::new();
    let mut scaffold_files = BTreeMap::new();

    generated_files.insert(
        PathBuf::from("generated/DO_NOT_EDIT"),
        "Files in this directory are generated by baml_rust_workspace.\n\
         Do not edit them by hand — re-run native codegen to update.\n"
            .to_string(),
    );

    // 1. `generated/common_bindings/`
    generated_files.insert(
        PathBuf::from("generated/common_bindings/Cargo.toml"),
        emit_common::emit_common_cargo_toml(plan, opts),
    );
    generated_files.insert(
        PathBuf::from("generated/common_bindings/src/lib.rs"),
        emit_common::emit_common_lib_rs(plan),
    );

    // 2. Per-crate `generated/bindings_<crate>/`, `generated/glue_<crate>/`, and `crates/<crate>/`.
    for crate_plan in plan.crates.values() {
        let bindings_dir = format!("generated/bindings_{}", crate_plan.crate_name);
        generated_files.insert(
            PathBuf::from(format!("{bindings_dir}/Cargo.toml")),
            emit_bindings::emit_bindings_cargo_toml(plan, crate_plan, opts),
        );
        generated_files.insert(
            PathBuf::from(format!("{bindings_dir}/src/lib.rs")),
            emit_bindings::emit_bindings_lib_rs(plan, crate_plan),
        );

        let glue_dir = format!("generated/glue_{}", crate_plan.crate_name);
        generated_files.insert(
            PathBuf::from(format!("{glue_dir}/Cargo.toml")),
            emit_glue::emit_glue_cargo_toml(plan, crate_plan, opts),
        );
        generated_files.insert(
            PathBuf::from(format!("{glue_dir}/src/lib.rs")),
            emit_glue::emit_glue_lib_rs(crate_plan, plan.is_stdlib),
        );

        if opts.emit_scaffolds {
            let crate_dir = format!("crates/{}", crate_plan.crate_name);
            scaffold_files.insert(
                PathBuf::from(format!("{crate_dir}/Cargo.toml")),
                emit_scaffold::emit_scaffold_cargo_toml(crate_plan),
            );
            scaffold_files.insert(
                PathBuf::from(format!("{crate_dir}/src/lib.rs")),
                emit_scaffold::emit_scaffold_lib_rs(plan, crate_plan),
            );
        }
    }

    let sdk_crates_dir = match &opts.runtime_dep {
        RuntimeDepSpec::SdkSymlink(dir) => Some(resolve_sdk_dir(dir)),
        RuntimeDepSpec::Path(_) | RuntimeDepSpec::Version(_) => None,
    };

    GeneratedWorkspace {
        workspace_manifest,
        gitignore: "generated/\ntarget/\n".to_string(),
        sdk_crates_dir,
        generated_files,
        scaffold_files,
    }
}

fn resolve_sdk_dir(dir: &Path) -> PathBuf {
    if dir.is_absolute() {
        dir.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        let abs = cwd.join(dir);
        std::fs::canonicalize(&abs).unwrap_or(abs)
    } else {
        dir.to_path_buf()
    }
}

/// Self-contained single-crate source bundle for one `rust "<crate>"` target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleCrateSources {
    pub bindings_rs: String,
    pub glue_rs: String,
    pub scaffold_rs: String,
}

/// Output of [`generate_single_crate_bundle`]: one shared `common_bindings`
/// crate plus one self-contained `(bindings_rs, glue_rs, scaffold_rs)` per
/// planned crate (used for workspace-resident `std_*` stdlib crates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleCrateBundle {
    pub common_lib_rs: String,
    pub crates: BTreeMap<String, SingleCrateSources>,
}

/// Generates single-crate workspace sources (`common_bindings` + per-crate
/// `bindings.rs`, `glue.rs`, and `lib.rs` scaffold) from a package's `.bcu`
/// and dependency `.bmeta`s.
pub fn generate_single_crate_bundle(
    pkg_name: &str,
    common_crate_name: &str,
    bcu: &BcuModule,
    dep_metas: &[&BcuMeta],
    opts: &CodegenOptions,
) -> Result<SingleCrateBundle, CodegenError> {
    let plan = build_plan(pkg_name, bcu, dep_metas, opts)?;
    let common_lib_rs = emit_common::emit_common_lib_rs_for_workspace(&plan);
    let bindings_root = quote::quote! { crate::bindings };
    let user_root = quote::quote! { crate };

    let mut crates = BTreeMap::new();
    for (name, crate_plan) in &plan.crates {
        let bindings_rs = emit_bindings::emit_bindings_lib_rs_with_roots(
            &plan,
            crate_plan,
            &bindings_root,
            Some(&user_root),
            common_crate_name,
            true,
        );
        let glue_rs = emit_glue::emit_glue_lib_rs_with_roots(
            crate_plan,
            &bindings_root,
            &user_root,
            true,
            true,
            plan.is_stdlib,
        );
        let scaffold_rs =
            emit_scaffold::emit_scaffold_lib_rs_with_roots(&plan, crate_plan, &bindings_root, true);
        crates.insert(
            name.clone(),
            SingleCrateSources {
                bindings_rs,
                glue_rs,
                scaffold_rs,
            },
        );
    }

    Ok(SingleCrateBundle {
        common_lib_rs,
        crates,
    })
}
