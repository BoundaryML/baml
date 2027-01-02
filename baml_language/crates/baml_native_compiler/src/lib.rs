//! Prebuilt native static archive (`libbaml_native_compiler.a` / `baml_native_compiler.lib`)
//! for in-process `reflect.Package.compile` on native Cranelift binaries.
//!
//! Linked into a native executable ONLY when `baml_cranelift::compile` reports
//! `NativeObject::reaches_runtime_compile == true`:
//! - Ordinary native binaries never link this archive (**0 bytes** of compiler).
//! - Binaries reaching `reflect.Package.compile` emit a call to
//!   [`baml_native_compiler_init`] from `baml_program_init`, which registers
//!   the C-ABI compile/free callbacks with `bex2_runtime`.
//! - Compiles only the single dynamic package against precompiled stdlib
//!   interfaces and mounted `PackageInterface` stubs via
//!   `baml_macros::dynamic::respond` +
//!   `baml_cranelift::compile_dynamic_scion`, returning a single-pass
//!   relocatable [`bex2_abi::Scion`].

#![allow(unsafe_code)]

use baml_bcu::mir::OptLevel;
use baml_cranelift::{CompileOptions, RuntimeProfile, TargetTriple};
use baml_native_plan::scion_plan::DynamicPackagePlan;
use bex2_abi::{CompilerRequest, ScionCompileResponse, UnitDiagnostic};

/// Compiles a [`CompilerRequest`] into a relocatable native [`bex2_abi::Scion`]
/// (`ArenaImage` + `ScionCode::Native`) for the current host architecture.
pub fn compile_scion(request: &CompilerRequest) -> ScionCompileResponse {
    let opt_level = OptLevel::default();
    baml_macros::dynamic::respond(request, opt_level, |compiled| {
        let plan = DynamicPackagePlan::new(&compiled.linked, &compiled.origins);
        let opts = CompileOptions {
            opt_level,
            profile: RuntimeProfile::Release,
            emit_clif: false,
            emit_disassembly: false,
        };
        let mut scion = baml_cranelift::compile_dynamic_scion(
            &plan,
            compiled.surface_bytes,
            &TargetTriple::host(),
            &opts,
        )
        .map_err(|error| vec![UnitDiagnostic::error("E_NATIVE_EMIT", error.to_string())])?;
        scion.diagnostics = compiled.warnings;
        Ok(Box::new(scion))
    })
}

#[cfg(not(test))]
mod c_abi {
    use std::alloc::{Layout, alloc, dealloc};

    use bex2_abi::{CompilerRequest, ScionCompileResponse, UnitDiagnostic};

    use super::compile_scion;

    fn err_response(code: &str, message: impl Into<String>) -> ScionCompileResponse {
        ScionCompileResponse::Err(vec![UnitDiagnostic::error(code, message)])
    }

    unsafe extern "C" {
        fn baml_rt_register_native_compiler(
            compile: unsafe extern "C" fn(
                req_ptr: *const u8,
                req_len: usize,
                out_ptr: *mut *mut u8,
                out_len: *mut usize,
            ) -> i32,
            free: unsafe extern "C" fn(ptr: *mut u8, len: usize),
        );
    }

    unsafe extern "C" fn baml_native_compile_scion(
        req_ptr: *const u8,
        req_len: usize,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32 {
        if req_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        // SAFETY: caller guarantees `req_ptr` is readable for `req_len` bytes.
        let slice = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
        let resp =
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || match borsh::from_slice::<CompilerRequest>(slice) {
                    Ok(req) => compile_scion(&req),
                    Err(err) => err_response(
                        "E_COMPILER_DECODE",
                        format!("failed to decode dynamic compilation request: {err}"),
                    ),
                },
            )) {
                Ok(resp) => resp,
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("internal compiler panic");
                    err_response("E_COMPILER_ICE", format!("native compiler panicked: {msg}"))
                }
            };
        let Ok(bytes) = borsh::to_vec(&resp) else {
            return -1;
        };
        if bytes.is_empty() {
            return -1;
        }
        let Ok(layout) = Layout::from_size_align(bytes.len(), 1) else {
            return -1;
        };
        // SAFETY: `bytes.len() > 0` and alignment is 1.
        let dst = unsafe { alloc(layout) };
        if dst.is_null() {
            return -1;
        }
        // SAFETY: `dst` is freshly allocated with size `bytes.len()`, and `out_ptr`/`out_len`
        // are valid writable pointers checked non-null above.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            *out_ptr = dst;
            *out_len = bytes.len();
        }
        0
    }

    unsafe extern "C" fn baml_native_free_buffer(ptr: *mut u8, len: usize) {
        if ptr.is_null() || len == 0 {
            return;
        }
        if let Ok(layout) = Layout::from_size_align(len, 1) {
            // SAFETY: `ptr` was allocated by `baml_native_compile_scion` with `Layout::from_size_align(len, 1)`.
            unsafe { dealloc(ptr, layout) };
        }
    }

    /// Entrypoint called by `baml_program_init` in native binaries that reach
    /// `reflect.Package.compile`. Installs the in-process Cranelift scion compiler
    /// into `bex2_runtime`.
    #[unsafe(no_mangle)]
    pub extern "C" fn baml_native_compiler_init() {
        // SAFETY: registers valid `extern "C"` function pointers with `bex2_runtime`.
        unsafe {
            baml_rt_register_native_compiler(baml_native_compile_scion, baml_native_free_buffer);
        }
    }
}

#[cfg(not(test))]
pub use c_abi::baml_native_compiler_init;

#[cfg(test)]
mod tests {
    use baml_db::dynamic::testing::{request, request_mounting};
    use bex2_abi::{CompilerRequest, ScionCode, ScionCompileResponse};

    use super::compile_scion;

    #[test]
    fn compiles_standalone_package_to_valid_native_scion() {
        let req = CompilerRequest::Compile(request(
            "dyn_native_test",
            &[(
                "main.baml",
                "function add(a: int, b: int) -> int { return a + b; }",
            )],
        ));
        let resp = compile_scion(&req);
        let ScionCompileResponse::Ok(scion) = resp else {
            panic!("expected Ok scion, got {resp:?}");
        };
        assert!(
            matches!(scion.code, ScionCode::Native { .. }),
            "expected ScionCode::Native"
        );
        assert!(
            !scion.image.contents.text.is_empty(),
            "native scion text section should be non-empty"
        );
        assert_eq!(scion.image.contents.packages.len(), 1);
        assert!(scion.diagnostics.is_empty());
    }

    #[test]
    fn preserves_compiler_warnings_in_native_scion() {
        let req = CompilerRequest::Compile(request(
            "dyn_warn_test",
            &[(
                "main.baml",
                r#"function main() -> string { if (true) { "taken" } else { "unreachable" } }"#,
            )],
        ));
        let resp = compile_scion(&req);
        let ScionCompileResponse::Ok(scion) = resp else {
            panic!("expected Ok scion, got {resp:?}");
        };
        assert_eq!(scion.diagnostics.len(), 1);
        assert_eq!(scion.diagnostics[0].code, "E0167");
        assert_eq!(
            scion.diagnostics[0].severity,
            bex2_abi::DiagnosticSeverity::Warning
        );
        assert_eq!(scion.diagnostics[0].annotations.len(), 2);
    }

    #[test]
    fn code_links_to_the_macro_of_a_mounted_package() {
        let tools = request(
            "tools",
            &[(
                "main.baml",
                "macro function logged(own f: ast.Function) -> ast.Item[] { [own f] }",
            )],
        );
        let app = request_mounting(
            "tools",
            &tools,
            "app",
            &[(
                "main.baml",
                "function run(own f: ast.Function) -> int { tools.logged(own f).length() }",
            )],
        );
        // The package lists its macro by name, too.
        for request in [tools, app] {
            let resp = compile_scion(&CompilerRequest::Compile(request));
            let ScionCompileResponse::Ok(scion) = resp else {
                panic!("expected Ok scion, got {resp:?}");
            };
            let texts = &scion.image.contents.texts;
            assert!(texts.contains(&"logged".to_owned()), "{texts:?}");
        }
    }
}
