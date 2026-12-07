//! `baml pack --native --shared`: the program as a shared library that hosts
//! call through the `baml_lib_*` C functions of `bex2_boundary`.
//!
//! The program object is compiled in library mode (no CLI dispatch) with
//! every user-callable free function of the root package as an export, and
//! linked with `libbex2_boundary.a` (built with its `library` feature; it
//! contains `bex2_runtime`), the `libstd_*.a` archives the program needs,
//! and a small assembly file holding the boundary manifest (facts the
//! run-time export table lacks, computed here from the linked MIR). Only the
//! `baml_lib_*` symbols are exported.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::{
    FuncId,
    mir::{Constant, MirFunctionKind, Operand, Terminator},
};
use baml_mir_linker::LinkedMirProgram;

const BOUNDARY_LIB_ENV: &str = "BAML_BOUNDARY_LIB";

/// C functions exported by a `--shared` library (see `bex2_boundary/baml_lib.h`).
pub(crate) const BOUNDARY_EXPORTS: &[&str] = &[
    "baml_lib_init",
    "baml_lib_shutdown",
    "baml_lib_describe",
    "baml_lib_call",
    "baml_lib_call_sync",
    "baml_lib_take",
    "baml_lib_cancel",
    "baml_lib_wake_fd",
    "baml_lib_next_event",
    "baml_lib_stats",
    "baml_lib_release",
    "baml_lib_interface_digest",
    "baml_lib_host_reply",
    "baml_lib_reply_sync",
];

/// `--boundary-lib`, then `BAML_BOUNDARY_LIB`, then next to the runtime library.
pub(crate) fn resolve_boundary_lib(
    explicit: Option<&Path>,
    runtime_lib: Option<&Path>,
) -> Result<PathBuf> {
    let check = |p: PathBuf, src: &str| {
        if p.is_file() {
            Ok(p)
        } else {
            Err(anyhow!(
                "boundary library not found at `{}` (from {src}); build it with \
                 `cargo build -p bex2_boundary --features library`",
                p.display()
            ))
        }
    };
    if let Some(p) = explicit {
        return check(p.to_path_buf(), "--boundary-lib");
    }
    if let Some(v) = baml_env::os_var(BOUNDARY_LIB_ENV).filter(|v| !v.is_empty()) {
        return check(PathBuf::from(v), BOUNDARY_LIB_ENV);
    }
    if let Some(dir) = runtime_lib.and_then(Path::parent) {
        return check(
            dir.join("libbex2_boundary.a"),
            "the runtime library's directory",
        );
    }
    Err(anyhow!(
        "cannot find `libbex2_boundary.a`: pass --boundary-lib or set {BOUNDARY_LIB_ENV}"
    ))
}

/// Which functions can wait (sleep, await, spawn, do I/O, call a function
/// value or a Rust `async` function), transitively over direct calls.
/// Conservative: an interface call or a function value counts as waiting.
pub(crate) fn may_wait(linked: &LinkedMirProgram, count: usize) -> Vec<bool> {
    let mut waits = vec![false; count];
    let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (raw, wait) in waits.iter_mut().enumerate() {
        let (_, lf) = linked.func(FuncId::new(raw as u32));
        let mir = &lf.body;
        let direct = match &mir.kind {
            MirFunctionKind::Builtin { kind, rust, .. } => {
                matches!(kind, baml_bcu::mir::BuiltinKind::Io)
                    || rust
                        .as_ref()
                        .is_some_and(|r| r.directives.has(baml_db::RustDirective::Async))
            }
            MirFunctionKind::Bytecode(body) => {
                let mut w = false;
                for bb in &body.blocks {
                    match &bb.terminator {
                        Some(
                            Terminator::Spawn { .. }
                            | Terminator::Await { .. }
                            | Terminator::CallValue { .. }
                            | Terminator::VirtualCall { .. },
                        ) => w = true,
                        Some(Terminator::HeapCall { op, .. }) if op.may_suspend() => w = true,
                        Some(Terminator::Call {
                            callee: Operand::Constant(Constant::Function(callee)),
                            ..
                        }) => callers
                            .entry(callee.as_usize() as u32)
                            .or_default()
                            .push(raw as u32),
                        Some(Terminator::Call { .. }) => w = true,
                        _ => {}
                    }
                }
                w || !mir.lambdas.is_empty()
            }
        };
        *wait = direct;
    }
    let mut work: Vec<u32> = (0..count as u32).filter(|&i| waits[i as usize]).collect();
    while let Some(f) = work.pop() {
        if let Some(cs) = callers.get(&f) {
            for &c in cs {
                if !waits[c as usize] {
                    waits[c as usize] = true;
                    work.push(c);
                }
            }
        }
    }
    waits
}

/// The manifest JSON for the export list `funcs` (see `bex2_boundary::manifest`).
pub(crate) fn manifest_json(linked: &LinkedMirProgram, funcs: &[(FuncId, String)]) -> String {
    let total = linked.funcs.len();
    let waits = may_wait(linked, total);
    let functions: Vec<serde_json::Value> = funcs
        .iter()
        .map(|(fid, qualified)| {
            serde_json::json!({
                "qualified_name": qualified,
                "may_wait": waits.get(fid.as_usize()).copied().unwrap_or(true),
            })
        })
        .collect();
    serde_json::json!({"version": 1, "functions": functions}).to_string()
}

/// Assembly defining `baml_boundary_manifest` / `baml_boundary_manifest_len`.
fn manifest_asm(json: &str, darwin: bool) -> String {
    let (sec, p) = if darwin {
        (".section __DATA,__const", "_")
    } else {
        (".section .rodata", "")
    };
    let mut s = format!(
        "{sec}\n.globl {p}baml_boundary_manifest\n.p2align 3\n{p}baml_boundary_manifest:\n"
    );
    for chunk in json.as_bytes().chunks(32) {
        let bytes: Vec<String> = chunk.iter().map(u8::to_string).collect();
        s.push_str(&format!(".byte {}\n", bytes.join(",")));
    }
    s.push_str(&format!(
        ".byte 0\n.p2align 3\n.globl {p}baml_boundary_manifest_len\n{p}baml_boundary_manifest_len:\n.quad {}\n",
        json.len()
    ));
    if !darwin {
        s.push_str(".section .note.GNU-stack,\"\",@progbits\n");
    }
    s
}

/// Links the program object, the manifest, the std archives and the
/// boundary library into a shared library exporting only `baml_lib_*`.
pub(crate) fn link_shared_library(
    object: &[u8],
    manifest: &str,
    boundary_lib: &Path,
    std_libs: &[PathBuf],
    needs_io_runtime: bool,
    output_path: &Path,
    target_triple: &str,
) -> Result<()> {
    let darwin = target_triple.contains("apple-darwin");
    if !darwin && !target_triple.contains("linux") {
        anyhow::bail!("`--shared` supports macOS and Linux targets only, not `{target_triple}`");
    }
    let out_dir = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(out_dir)?;
    let staging = tempfile::Builder::new()
        .prefix(".baml-shared-link-")
        .tempdir_in(out_dir)?;
    let obj = staging.path().join("module.o");
    fs::write(&obj, object)?;
    let asm = staging.path().join("manifest.s");
    fs::write(&asm, manifest_asm(manifest, darwin))?;
    let staged = staging.path().join("out.lib");
    let install_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("libbaml.dylib")
        .to_string();

    let cc = baml_env::os_var("BAML_CC")
        .or_else(|| baml_env::os_var("CC"))
        .unwrap_or_else(|| OsString::from("cc"));
    let mut cmd = Command::new(&cc);
    if darwin {
        let exports = staging.path().join("exports.txt");
        let list: String = BOUNDARY_EXPORTS.iter().map(|s| format!("_{s}\n")).collect();
        fs::write(&exports, list)?;
        if target_triple.starts_with("aarch64") {
            cmd.args(["-arch", "arm64"]);
        } else if target_triple.starts_with("x86_64") {
            cmd.args(["-arch", "x86_64"]);
        }
        cmd.arg("-dynamiclib");
        for name in BOUNDARY_EXPORTS {
            cmd.arg(format!("-Wl,-u,_{name}"));
        }
        cmd.arg(&obj).arg(&asm);
        cmd.args(std_libs);
        cmd.arg(boundary_lib)
            .arg("-o")
            .arg(&staged)
            .arg("-Wl,-dead_strip")
            .arg(format!("-Wl,-install_name,@rpath/{install_name}"));
        let mut ex = OsString::from("-Wl,-exported_symbols_list,");
        ex.push(exports.as_os_str());
        cmd.arg(ex);
        if needs_io_runtime {
            cmd.args([
                "-framework",
                "Security",
                "-framework",
                "CoreFoundation",
                "-framework",
                "SystemConfiguration",
            ]);
        }
    } else {
        let script = staging.path().join("exports.map");
        let globals: String = BOUNDARY_EXPORTS.iter().map(|s| format!("{s}; ")).collect();
        fs::write(&script, format!("{{ global: {globals}local: *; }};\n"))?;
        cmd.arg("-shared");
        for name in BOUNDARY_EXPORTS {
            cmd.arg(format!("-Wl,--require-defined={name}"));
        }
        cmd.arg(&obj).arg(&asm).arg("-Wl,--start-group");
        cmd.args(std_libs);
        cmd.arg(boundary_lib)
            .arg("-Wl,--end-group")
            .arg("-o")
            .arg(&staged)
            .arg(format!("-Wl,-soname,{install_name}"));
        let mut sc = OsString::from("-Wl,--version-script=");
        sc.push(script.as_os_str());
        cmd.arg(sc)
            .args(["-Wl,--gc-sections", "-lm", "-lpthread", "-ldl"]);
    }
    let output = cmd
        .output()
        .with_context(|| format!("failed to invoke linker `{}`", cc.to_string_lossy()))?;
    if !output.status.success() {
        anyhow::bail!(
            "shared library link failed:\n{}{}",
            String::from_utf8_lossy(&output.stderr).trim_end(),
            String::from_utf8_lossy(&output.stdout).trim_end()
        );
    }
    fs::rename(&staged, output_path)
        .with_context(|| format!("failed to install {}", output_path.display()))?;
    Ok(())
}
