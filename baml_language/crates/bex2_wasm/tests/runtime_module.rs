//! Checks the built runtime module (`runtime.wasm`) against the ABI that
//! compiled programs and the host expect.
//!
//! The module is built by `crates/bex2_wasm/build-runtime.sh`, which the
//! nextest setup script `bex2_wasm_runtime` runs before this package's tests.
//! `BAML_WASM_RUNTIME` overrides the module path.

// The runtime modules are built by a bash script (the nextest setup script
// `bex2_wasm_runtime`), which runs on unix hosts only.
#![cfg(unix)]

mod common;

use std::collections::BTreeSet;

use baml_native_plan::runtime_imports::RUNTIME_IMPORTS;
use baml_wasm::link::{RuntimeModuleInfo, check_runtime_imports, format_import_mismatches};
use common::{crates_dir, runtime_module};
use wasm_encoder::ValType;

/// Runtime imports that only the native executable's entry point uses; a wasm
/// module starts through `baml_wasm_*` instead.
const NATIVE_ONLY_IMPORTS: &[&str] = &["baml_rt_main"];

fn info() -> RuntimeModuleInfo {
    let (path, bytes) = runtime_module("full");
    RuntimeModuleInfo::parse(&bytes)
        .unwrap_or_else(|e| panic!("{} is not a valid runtime module: {e}", path.display()))
}

#[test]
fn every_runtime_import_matches_the_module() {
    let info = info();
    let imports = RUNTIME_IMPORTS
        .iter()
        .filter(|i| !NATIVE_ONLY_IMPORTS.contains(&i.symbol));
    let mismatches = check_runtime_imports(&info, imports);
    assert!(
        mismatches.is_empty(),
        "{}",
        format_import_mismatches(&mismatches)
    );
}

#[test]
fn exports_memory_growable_table_and_worker_global() {
    let info = info();
    assert_eq!(info.memory_export.as_deref(), Some("memory"));
    assert_eq!(
        info.table_export.as_deref(),
        Some("__indirect_function_table")
    );
    assert_eq!(info.table_max, None, "the table must be growable");
    let worker = info
        .globals
        .get("BAML_WASM_WORKER")
        .expect("BAML_WASM_WORKER is exported");
    assert_eq!(worker.ty, ValType::I32);
    assert!(!worker.mutable, "BAML_WASM_WORKER must be immutable");
    let addr = worker
        .const_i32
        .expect("BAML_WASM_WORKER has a constant address");
    assert!(addr > 0 && addr % 16 == 0, "worker address {addr:#x}");
}

/// The host entry points and their wasm signatures (see `WASM_BACKEND.md`,
/// "Host interface > Exports").
#[test]
fn host_entry_points_have_their_documented_signatures() {
    use ValType::{F64, I32, I64};
    let _ = F64;
    let expected: &[(&str, &[ValType], &[ValType])] = &[
        ("baml_wasm_init", &[I32, I32], &[I32]),
        ("baml_wasm_register_program", &[I32], &[I32]),
        ("baml_wasm_call", &[I32, I32, I32, I32, I32], &[I32]),
        ("baml_wasm_poll", &[I32, I32], &[I32]),
        ("baml_wasm_tick", &[I64, I32], &[I32]),
        ("baml_wasm_last_error", &[I32], &[I32]),
        ("baml_wasm_panic_message", &[I32], &[I32]),
        ("baml_wasm_alloc", &[I32], &[I32]),
        ("baml_wasm_free", &[I32, I32], &[]),
        ("baml_wasm_complete", &[I32, I32, I32, I32], &[]),
        ("baml_wasm_vfs_write_file", &[I32, I32, I32, I32], &[I32]),
        ("baml_wasm_vfs_read_file", &[I32, I32, I32], &[I32]),
        ("baml_wasm_vfs_stat", &[I32, I32, I32], &[I32]),
        ("baml_wasm_vfs_list_dir", &[I32, I32, I32], &[I32]),
        ("baml_wasm_vfs_remove", &[I32, I32, I32], &[I32]),
        ("baml_wasm_vfs_mkdir", &[I32, I32], &[I32]),
        ("baml_wasm_vfs_clear", &[], &[]),
        ("baml_wasm_vfs_set_cwd", &[I32, I32], &[I32]),
        ("baml_wasm_vfs_drain_changes", &[I32], &[I32]),
    ];
    let info = info();
    let mut problems = Vec::new();
    for (name, params, results) in expected {
        match info.function(name) {
            None => problems.push(format!("{name}: not exported")),
            Some(sig) if sig.params != *params || sig.results != *results => {
                problems.push(format!("{name}: {:?} -> {:?}", sig.params, sig.results));
            }
            Some(_) => {}
        }
    }
    let documented: BTreeSet<&str> = expected.iter().map(|(n, _, _)| *n).collect();
    for name in info.functions.keys() {
        if name.starts_with("baml_wasm_") && !documented.contains(name.as_str()) {
            problems.push(format!("{name}: exported but not documented here"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Every `__baml_rust_*` function a `std_*` crate defines is exported, so a
/// program module can import it.
#[test]
fn every_standard_library_native_is_exported() {
    let info = info();
    let mut missing = Vec::new();
    let mut total = 0;
    let mut dirs: Vec<_> = std::fs::read_dir(crates_dir())
        .expect("crates directory")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("std_"))
        })
        .collect();
    dirs.sort();
    for dir in dirs {
        let Ok(glue) = std::fs::read_to_string(dir.join("src/glue.rs")) else {
            continue;
        };
        let mut rest = glue.as_str();
        while let Some(at) = rest.find("fn __baml_rust_") {
            let start = at + "fn ".len();
            let name: String = rest[start..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            total += 1;
            if info.function(&name).is_none() {
                missing.push(format!("{} ({})", name, dir.display()));
            }
            rest = &rest[start..];
        }
    }
    assert!(
        total > 100,
        "found only {total} natives; did the glue layout change?"
    );
    assert!(
        missing.is_empty(),
        "{} of {total} natives are not exported:\n{}",
        missing.len(),
        missing.join("\n")
    );
}
