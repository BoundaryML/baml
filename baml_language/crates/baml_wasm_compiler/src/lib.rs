//! Standalone sidecar `compiler.wasm` for lazy `reflect.Package.compile`.
//!
//! Built as a separate `cdylib` (`scripts/build-wasm-compiler.sh`) with a
//! 16 MiB wasm shadow stack (`-z stack-size=16777216 --stack-first`) so:
//! - Normal BAML wasm apps carry **0 bytes** of compiler code.
//! - Compiler ICEs or OOMs trap only the disposable sidecar instance and
//!   cleanly surface as `CompilationError` in the host runtime.
//! - Reuses `baml_db` + `baml_wasm::compile_dynamic` directly in a single pass.

#![allow(unsafe_code)]

use std::{
    alloc::{Layout, alloc, dealloc},
    path::PathBuf,
};

use baml_bcu::mir::OptLevel;
use baml_db::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRootKind, SourceRootSpec};
use baml_native_plan::{CompileRoots, reloc::IdRelocation};
use baml_wasm::{CompileOptions, DynamicSpec, ModuleBases, RuntimeProfile};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// Input JSON request passed to [`compile_package`].
#[derive(Debug, Clone, Deserialize)]
pub struct SidecarCompileRequest {
    /// Virtual package name.
    pub package_name: String,
    /// Source files: `(relative_path, content)`.
    pub files: Vec<(String, String)>,
    /// Reserved linear memory base for the dynamic module.
    #[serde(default)]
    pub data_base: u32,
    /// Reserved indirect function table base (`>= 1`).
    #[serde(default)]
    pub table_base: u32,
    /// Reserved safepoint site base (`>= 1`).
    #[serde(default)]
    pub site_base: u32,
    /// Runtime package id assigned by the host.
    #[serde(default)]
    pub package_id: u32,
    /// First runtime `TypeDefId` assigned by the host.
    #[serde(default)]
    pub type_def_base: u32,
    /// First runtime global slot assigned by the host.
    #[serde(default)]
    pub global_base: u32,
    /// First runtime static type index assigned by the host.
    #[serde(default)]
    pub type_index_base: u32,
    /// Optional mapping of host package canonical name -> runtime package id
    /// (for linking non-root packages such as `baml` against the host).
    #[serde(default)]
    pub host_package_ids: std::collections::BTreeMap<String, u32>,
    /// When `true`, compile at dummy bases and return only size/count metrics
    /// (`wasm_b64` left empty) so the host can reserve exact placements first.
    #[serde(default)]
    pub dry_run: bool,
}

/// One structured diagnostic returned on compile failure.
#[derive(Debug, Clone, Serialize)]
pub struct SidecarDiagnostic {
    pub code: String,
    pub message: String,
    pub severity: String,
    pub phase: String,
    pub title: String,
}

/// Output JSON response from [`compile_package`].
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "ok")]
pub enum SidecarCompileResponse {
    #[serde(rename = "true")]
    Ok {
        wasm_b64: String,
        type_def_count: u32,
        global_count: u32,
        data_len: u32,
        table_len: u32,
        site_count: u32,
        static_type_count: u32,
        descriptor_addr: u32,
    },
    #[serde(rename = "false")]
    Err { diagnostics: Vec<SidecarDiagnostic> },
}

/// Compiles a standalone dynamic BAML package in memory and emits a single-pass
/// dynamic `.wasm` module for the host's reserved bases.
pub fn compile_package(req: &SidecarCompileRequest) -> SidecarCompileResponse {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = match db.add_source_root(SourceRootSpec::new(
        PathBuf::from(format!("/{}", req.package_name)),
        SourceRootKind::Workspace,
    )) {
        Ok(r) => r,
        Err(e) => {
            return SidecarCompileResponse::Err {
                diagnostics: vec![SidecarDiagnostic {
                    code: "E_ROOT".to_string(),
                    message: e.to_string(),
                    severity: "error".to_string(),
                    phase: "load".to_string(),
                    title: "failed to register source root".to_string(),
                }],
            };
        }
    };
    for (rel, content) in &req.files {
        let p = PathBuf::from(format!("/{}/{rel}", req.package_name));
        db.add_or_update_file_in(root, &p, content);
    }

    let diagnostics = ProjectDiagnostics::collect(&db);
    let world = match CheckedWorld::check(&diagnostics, root) {
        Ok(w) => w,
        Err(refused) => {
            let diags = refused
                .errors()
                .iter()
                .map(|d| SidecarDiagnostic {
                    code: d.code().to_string(),
                    message: d.message.clone(),
                    severity: "error".to_string(),
                    phase: format!("{:?}", d.phase),
                    title: d.message.clone(),
                })
                .collect();
            return SidecarCompileResponse::Err { diagnostics: diags };
        }
    };

    let mut linked = match world.compile_linked_mir(OptLevel::One) {
        Ok(p) => p,
        Err(e) => {
            return SidecarCompileResponse::Err {
                diagnostics: vec![SidecarDiagnostic {
                    code: "E_MIR_COMPILE".to_string(),
                    message: e.to_string(),
                    severity: "error".to_string(),
                    phase: "mir".to_string(),
                    title: "MIR lowering failed".to_string(),
                }],
            };
        }
    };

    let pkg_idx = linked.root_package;
    linked.init_order = vec![pkg_idx];
    let roots = CompileRoots::root_package(&linked);
    let type_def_count = u32::try_from(linked.type_defs.len()).unwrap_or(0);
    let global_count = u32::try_from(linked.globals.len()).unwrap_or(0);

    let reloc = IdRelocation {
        type_defs: (0..type_def_count).map(|i| req.type_def_base + i).collect(),
        globals: (0..global_count).map(|i| req.global_base + i).collect(),
        packages: linked
            .packages
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if p.idx == pkg_idx {
                    req.package_id
                } else {
                    p.meta
                        .claimed
                        .name
                        .as_deref()
                        .and_then(|name| req.host_package_ids.get(name).copied())
                        .unwrap_or_else(|| u32::try_from(i).unwrap_or(0))
                }
            })
            .collect(),
        type_index_base: req.type_index_base,
    };

    let spec = DynamicSpec {
        reloc,
        package: pkg_idx,
        type_def_base: req.type_def_base,
        type_def_count,
        global_base: req.global_base,
        global_count,
    };

    let bases = ModuleBases {
        data_base: if req.dry_run { 16 } else { req.data_base },
        table_base: if req.dry_run {
            1
        } else {
            req.table_base.max(1)
        },
        site_base: if req.dry_run { 1 } else { req.site_base.max(1) },
    };
    let options = CompileOptions {
        opt_level: OptLevel::One,
        profile: RuntimeProfile::Release,
        emit_names: false,
        preemption_polls: true,
        export_functions: false,
    };

    match baml_wasm::compile_dynamic(&linked, &roots, bases, &options, spec) {
        Ok(obj) => SidecarCompileResponse::Ok {
            wasm_b64: if req.dry_run {
                String::new()
            } else {
                base64::engine::general_purpose::STANDARD.encode(&obj.bytes)
            },
            type_def_count,
            global_count,
            data_len: obj.data_len,
            table_len: obj.table_len,
            site_count: obj.site_count,
            static_type_count: obj.static_type_count,
            descriptor_addr: obj.descriptor_addr,
        },
        Err(e) => SidecarCompileResponse::Err {
            diagnostics: vec![SidecarDiagnostic {
                code: "E_WASM_EMIT".to_string(),
                message: e.to_string(),
                severity: "error".to_string(),
                phase: "codegen".to_string(),
                title: "WebAssembly emission failed".to_string(),
            }],
        },
    }
}

/// Allocates `len` bytes inside `compiler.wasm`'s linear memory.
#[unsafe(no_mangle)]
pub extern "C" fn baml_compiler_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return std::ptr::null_mut();
    };
    unsafe { alloc(layout) }
}

/// Frees a buffer previously allocated by [`baml_compiler_alloc`].
///
/// # Safety
/// `ptr` must either be null or have been returned by [`baml_compiler_alloc`] with
/// the same `len` and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_compiler_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 1) {
        unsafe { dealloc(ptr, layout) };
    }
}

/// Compiles a JSON [`SidecarCompileRequest`] at `(req_ptr, req_len)` and writes
/// the JSON [`SidecarCompileResponse`] `(ptr, len)` as two `u32`s to `out_pair`.
/// Returns `0` on success, `-1` on invalid JSON or OOM.
///
/// # Safety
/// `req_ptr` must be valid for reads of `req_len` bytes, and `out_pair` must be
/// valid for writing two consecutive `u32` values (8 bytes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_compiler_compile(
    req_ptr: *const u8,
    req_len: usize,
    out_pair: *mut u32,
) -> i32 {
    if req_ptr.is_null() || out_pair.is_null() {
        return -1;
    }
    let slice = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
    let req: SidecarCompileRequest = match serde_json::from_slice(slice) {
        Ok(r) => r,
        Err(_) => return -1,
    };
    let resp = compile_package(&req);
    let Ok(bytes) = serde_json::to_vec(&resp) else {
        return -1;
    };
    let dst = baml_compiler_alloc(bytes.len());
    if dst.is_null() {
        return -1;
    }
    let (Ok(dst_u32), Ok(len_u32)) = (u32::try_from(dst as usize), u32::try_from(bytes.len()))
    else {
        unsafe { baml_compiler_free(dst, bytes.len()) };
        return -1;
    };
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        out_pair.write_unaligned(dst_u32);
        out_pair.add(1).write_unaligned(len_u32);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_compiles_valid_package_and_emits_valid_dynamic_wasm() {
        let req = SidecarCompileRequest {
            package_name: "dyn_pkg".to_string(),
            files: vec![(
                "main.baml".to_string(),
                "function add(a: int, b: int) -> int { return a + b; }".to_string(),
            )],
            data_base: 0x0010_0000,
            table_base: 10,
            site_base: 100,
            package_id: 5,
            type_def_base: 50,
            global_base: 10,
            type_index_base: 20,
            host_package_ids: std::collections::BTreeMap::new(),
            dry_run: false,
        };
        match compile_package(&req) {
            SidecarCompileResponse::Ok {
                wasm_b64,
                data_len,
                table_len,
                descriptor_addr,
                ..
            } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(wasm_b64)
                    .expect("valid base64");
                baml_wasm::validate_module(&bytes).expect("dynamic wasm validates");
                assert!(data_len > 0);
                assert!(table_len > 0);
                assert!(descriptor_addr >= req.data_base);
            }
            SidecarCompileResponse::Err { diagnostics } => {
                panic!("expected Ok, got diagnostics: {diagnostics:?}");
            }
        }
    }

    #[test]
    fn sidecar_returns_rich_diagnostics_on_type_error() {
        let req = SidecarCompileRequest {
            package_name: "bad_pkg".to_string(),
            files: vec![(
                "main.baml".to_string(),
                "function bad() -> int { return \"not an int\"; }".to_string(),
            )],
            data_base: 0x0010_0000,
            table_base: 10,
            site_base: 100,
            package_id: 5,
            type_def_base: 50,
            global_base: 10,
            type_index_base: 20,
            host_package_ids: std::collections::BTreeMap::new(),
            dry_run: false,
        };
        match compile_package(&req) {
            SidecarCompileResponse::Err { diagnostics } => {
                assert!(!diagnostics.is_empty());
                assert!(!diagnostics[0].code.is_empty());
                assert!(!diagnostics[0].message.is_empty());
            }
            SidecarCompileResponse::Ok { .. } => panic!("expected compile error"),
        }
    }
}
