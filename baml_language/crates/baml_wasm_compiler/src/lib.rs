//! Standalone sidecar `compiler.wasm` for lazy `reflect.Package.compile`.
//!
//! Built as a standalone wasm32 sidecar by
//! `scripts/baml-native-toolchain build-libs --target wasm32-unknown-unknown`
//! with a 16 MiB wasm shadow stack (`-z stack-size=16777216 --stack-first`) so:
//! - Normal BAML wasm apps carry **0 bytes** of compiler code.
//! - Compiler ICEs or OOMs trap only the disposable sidecar instance and
//!   cleanly surface as `CompilationError` in the host runtime.
//! - Uses `baml_db::dynamic::compile_dynamic_package` (precompiled stdlib +
//!   mounted `PackageInterface` stubs + single-package MIR lowering) and
//!   `baml_wasm::compile_dynamic_scion` to emit a single-pass position-independent
//!   [`bex2_abi::Scion`] (`ArenaImage` + `ScionCode::Wasm`).

#![allow(unsafe_code)]

use std::alloc::{Layout, alloc, dealloc};

use baml_bcu::mir::OptLevel;
use baml_db::dynamic::{DynamicPackageOrigin, compile_dynamic_package};
use baml_native_plan::scion_plan::{DynamicPackagePlan, ScionDepOrigin};
use baml_wasm::{CompileOptions, RuntimeProfile};
use bex2_abi::{DynamicCompileRequest, ScionCompileResponse, UnitDiagnostic};

fn err_response(code: &str, message: impl Into<String>) -> ScionCompileResponse {
    ScionCompileResponse::Err(vec![UnitDiagnostic::error(code, message)])
}

/// Compiles a [`DynamicCompileRequest`] into a relocatable [`bex2_abi::Scion`]
/// (`ArenaImage` + `ScionCode::Wasm`) in a single pass.
pub fn compile_scion(req: &DynamicCompileRequest) -> ScionCompileResponse {
    let compiled = match compile_dynamic_package(req, OptLevel::default()) {
        Ok(compiled) => compiled,
        Err(diagnostics) => return ScionCompileResponse::Err(diagnostics),
    };

    let origins: Vec<ScionDepOrigin> = compiled
        .origins
        .iter()
        .map(|o| match o {
            DynamicPackageOrigin::Language(lang) => ScionDepOrigin::Language(*lang),
            DynamicPackageOrigin::Direct { edge } => ScionDepOrigin::Direct { edge: edge.clone() },
            DynamicPackageOrigin::Transitive { parent_pkg, edge } => ScionDepOrigin::Transitive {
                parent: parent_pkg.raw() as usize,
                edge: edge.clone(),
            },
        })
        .collect();

    let plan = DynamicPackagePlan::new(&compiled.linked, &origins);
    let opts = CompileOptions {
        opt_level: OptLevel::default(),
        profile: RuntimeProfile::Release,
        emit_names: false,
        preemption_polls: true,
        export_functions: false,
    };

    match baml_wasm::compile_dynamic_scion(&plan, compiled.surface_bytes, &opts) {
        Ok(mut scion) => {
            scion.diagnostics = compiled.warnings;
            ScionCompileResponse::Ok(Box::new(scion))
        }
        Err(e) => err_response("E_WASM_EMIT", e.to_string()),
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

/// Compiles a Borsh-encoded [`DynamicCompileRequest`] at `(req_ptr, req_len)` and
/// writes the Borsh-encoded [`ScionCompileResponse`] `(ptr, len)` as two `u32`s
/// to `out_pair`. Returns `0` on success, `-1` on invalid input or OOM.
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
    let req: DynamicCompileRequest = match borsh::from_slice(slice) {
        Ok(r) => r,
        Err(_) => return -1,
    };
    let resp = compile_scion(&req);
    let Ok(bytes) = borsh::to_vec(&resp) else {
        return -1;
    };
    let dst = baml_compiler_alloc(bytes.len());
    if dst.is_null() {
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        *out_pair = dst as u32;
        *out_pair.add(1) = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    }
    0
}

#[cfg(test)]
mod tests {
    use bex2_abi::{DynamicCompileRequest, ScionCode, ScionCompileResponse};

    use super::compile_scion;

    #[test]
    fn compiles_standalone_package_to_valid_wasm_scion() {
        let req = DynamicCompileRequest {
            package_name: "dyn_test".to_owned(),
            files: vec![(
                "main.baml".to_owned(),
                "function add(a: int, b: int) -> int { return a + b; }".to_owned(),
            )],
            nodes: baml_db::dynamic::language_nodes(1),
            direct_mounts: Vec::new(),
        };
        let resp = compile_scion(&req);
        let ScionCompileResponse::Ok(scion) = resp else {
            panic!("expected Ok(Scion), got {resp:?}");
        };
        assert_eq!(scion.image.contents.packages.len(), 1);
        assert!(scion.diagnostics.is_empty());
        match scion.code {
            ScionCode::Wasm {
                wasm_bytes,
                table_len,
                ..
            } => {
                assert!(!wasm_bytes.is_empty());
                assert!(table_len >= 1);
            }
            ScionCode::Native { .. } => panic!("expected Wasm scion"),
        }
    }

    #[test]
    fn preserves_compiler_warnings_in_wasm_scion() {
        let req = DynamicCompileRequest {
            package_name: "dyn_warn_test".to_owned(),
            files: vec![(
                "main.baml".to_owned(),
                r#"function main() -> string { if (true) { "taken" } else { "unreachable" } }"#
                    .to_owned(),
            )],
            nodes: baml_db::dynamic::language_nodes(1),
            direct_mounts: Vec::new(),
        };
        let resp = compile_scion(&req);
        let ScionCompileResponse::Ok(scion) = resp else {
            panic!("expected Ok(Scion), got {resp:?}");
        };
        assert_eq!(scion.diagnostics.len(), 1);
        assert_eq!(scion.diagnostics[0].code, "E0167");
        assert_eq!(
            scion.diagnostics[0].severity,
            bex2_abi::DiagnosticSeverity::Warning
        );
        assert_eq!(scion.diagnostics[0].annotations.len(), 2);
    }
}
