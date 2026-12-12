//! Links a `baml_cranelift` object into a native executable against the
//! static runtime archives (`libbex2_runtime.a` and the `libstd_*.a` crates it
//! needs), shared by `cranelift_e2e.rs` and `wasm_differential.rs`.

#![allow(dead_code)] // Each test binary uses a subset.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use baml_cranelift::NativeObject;

/// Locates `lib<crate_name>.a` next to the test binary's profile directory,
/// else under `target/fasttest`.
fn archive_path(filename: &str, hint: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(profile_dir) = exe.parent().and_then(Path::parent)
    {
        let candidate = profile_dir.join(filename);
        if candidate.exists() {
            return candidate;
        }
    }
    let fallback =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../target/fasttest/{filename}"));
    assert!(
        fallback.exists(),
        "{filename} not found at {} — run {hint} first",
        fallback.display()
    );
    fallback
}

/// Locates `libbex2_runtime.a` built by `cargo build --profile fasttest -p bex2_runtime --features entry,checks`.
pub fn runtime_archive_path() -> PathBuf {
    archive_path(
        "libbex2_runtime.a",
        "`cargo build --profile fasttest -p bex2_runtime --features entry,checks`",
    )
}

/// Locates `lib<crate_name>.a` built alongside `libbex2_runtime.a`.
pub fn std_archive_path(crate_name: &str) -> PathBuf {
    archive_path(
        &format!("lib{crate_name}.a"),
        "unified `cargo build --profile fasttest -p bex2_runtime -p std_* --features bex2_runtime/entry,bex2_runtime/checks`",
    )
}

/// Links `native_obj` against its required `libstd_*.a` archives and
/// `libbex2_runtime.a` in `dir` and returns the executable path.
pub fn link_native_executable(dir: &Path, name: &str, native_obj: &NativeObject) -> PathBuf {
    let obj_path = dir.join(format!("{name}.o"));
    let bin_path = dir.join(name);
    std::fs::write(&obj_path, &native_obj.object).expect("write .o file");

    let rt_lib = runtime_archive_path();
    let std_libs: Vec<PathBuf> = native_obj
        .needed_rust_crates
        .iter()
        .map(|crate_name| std_archive_path(crate_name))
        .collect();

    let mut cmd = Command::new("cc");
    cmd.arg(&obj_path);
    #[cfg(target_os = "linux")]
    {
        if !std_libs.is_empty() {
            cmd.arg("-Wl,--start-group");
            for lib in &std_libs {
                cmd.arg(lib);
            }
            cmd.arg(&rt_lib).arg("-Wl,--end-group");
        } else {
            cmd.arg(&rt_lib);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        for lib in &std_libs {
            cmd.arg(lib);
        }
        cmd.arg(&rt_lib);
    }
    cmd.arg("-o").arg(&bin_path);
    #[cfg(target_os = "macos")]
    if native_obj.needs_io_runtime {
        cmd.args([
            "-framework",
            "Security",
            "-framework",
            "CoreFoundation",
            "-framework",
            "SystemConfiguration",
        ]);
    }
    #[cfg(target_os = "linux")]
    cmd.args(["-rdynamic", "-lpthread", "-ldl", "-lm"]);

    let output = cmd.output().expect("invoke cc linker");
    assert!(
        output.status.success(),
        "cc link failed for `{name}`:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    bin_path
}
