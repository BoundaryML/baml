#![allow(unsafe_code)]

use baml_bcu::mir::OptLevel;
use baml_cranelift::{CompileOptions, RuntimeProfile, TargetTriple};
use baml_db::dynamic::{
    DynamicCompileInput, DynamicPackageOrigin, MountedPackageNode, compile_dynamic_package,
};
use baml_native_plan::scion_plan::{DynamicPackagePlan, ScionDepOrigin};
use bex2_abi::{ScionCompileDiagnostic, ScionCompileRequest, ScionCompileResponse};

fn err_response(code: &str, message: impl Into<String>) -> ScionCompileResponse {
    ScionCompileResponse::Err(vec![ScionCompileDiagnostic {
        code: code.to_owned(),
        message: message.into(),
        title: None,
        phase: None,
        primary_label: None,
        file: None,
        start: None,
        end: None,
        is_error: true,
    }])
}

fn normalize_relative_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("empty file path".to_owned());
    }
    if raw.contains('\0') {
        return Err(format!("invalid file path `{raw}`: contains NUL byte"));
    }
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        return Err(format!("invalid file path `{raw}`: must be relative"));
    }
    let bytes = replaced.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "invalid file path `{raw}`: drive-prefixed path is not allowed"
        ));
    }
    let mut parts = Vec::new();
    for seg in replaced.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!(
                "invalid file path `{raw}`: `..` traversal is not allowed"
            ));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err(format!("invalid file path `{raw}`: no filename component"));
    }
    Ok(parts.join("/"))
}

fn validate_package_root_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("package name must not be empty".to_owned());
    }
    if name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(format!("invalid package name `{name}`"));
    }
    Ok(())
}

pub fn compile_scion(req: &ScionCompileRequest) -> ScionCompileResponse {
    if let Err(msg) = validate_package_root_name(&req.package_name) {
        return err_response("E_INVALID_PACKAGE_NAME", msg);
    }
    let mut normalized_files = Vec::with_capacity(req.files.len());
    for (path, content) in &req.files {
        match normalize_relative_path(path) {
            Ok(norm) => normalized_files.push((norm, content.clone())),
            Err(msg) => return err_response("E_INVALID_FILE_PATH", msg),
        }
    }

    let input = DynamicCompileInput {
        package_name: req.package_name.clone(),
        files: normalized_files,
        nodes: req
            .nodes
            .iter()
            .map(|n| MountedPackageNode {
                id: n.id,
                name: n.name.clone(),
                lang_name: n.lang_name.clone(),
                interface_bytes: n.interface_bytes.clone(),
                edges: n.edges.clone(),
            })
            .collect(),
        direct_mounts: req.direct_mounts.clone(),
    };

    let compiled = match compile_dynamic_package(&input, OptLevel::default()) {
        Ok(c) => c,
        Err(diags) => {
            return ScionCompileResponse::Err(
                diags
                    .into_iter()
                    .map(|d| ScionCompileDiagnostic {
                        code: d.code,
                        message: d.message,
                        title: d.title,
                        phase: d.phase,
                        primary_label: d.primary_label,
                        file: d.file,
                        start: d.start,
                        end: d.end,
                        is_error: d.is_error,
                    })
                    .collect(),
            );
        }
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
        emit_clif: false,
        emit_disassembly: false,
    };

    match baml_cranelift::compile_dynamic_scion(
        &plan,
        compiled.surface_bytes,
        &TargetTriple::host(),
        &opts,
    ) {
        Ok(scion) => ScionCompileResponse::Ok(Box::new(scion)),
        Err(e) => err_response("E_NATIVE_EMIT", e.to_string()),
    }
}

#[cfg(not(test))]
mod c_abi {
    use std::alloc::{Layout, alloc, dealloc};

    use bex2_abi::ScionCompileRequest;

    use super::{compile_scion, err_response};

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
        let slice = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
        let resp =
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || match borsh::from_slice::<ScionCompileRequest>(slice) {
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
        let dst = unsafe { alloc(layout) };
        if dst.is_null() {
            return -1;
        }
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
            unsafe { dealloc(ptr, layout) };
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn baml_native_compiler_init() {
        unsafe {
            baml_rt_register_native_compiler(baml_native_compile_scion, baml_native_free_buffer);
        }
    }
}

#[cfg(not(test))]
pub use c_abi::baml_native_compiler_init;

#[cfg(test)]
mod tests {
    use bex2_abi::{ScionCode, ScionCompileRequest, ScionCompileResponse};

    use super::compile_scion;

    #[test]
    fn compiles_standalone_package_to_valid_native_scion() {
        let req = ScionCompileRequest {
            package_name: "dyn_native_test".to_owned(),
            files: vec![(
                "main.baml".to_owned(),
                "function add(a: int, b: int) -> int { return a + b; }".to_owned(),
            )],
            nodes: Vec::new(),
            direct_mounts: Vec::new(),
        };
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
    }
}
