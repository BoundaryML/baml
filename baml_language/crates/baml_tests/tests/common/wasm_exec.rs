//! Runs the native end-to-end programs on the WebAssembly backend.
//!
//! With `BAML_E2E_BACKEND=wasm`, `cranelift_e2e.rs` compiles each program a
//! second time with `baml_wasm::compile`, links it into the runtime module
//! (`runtime.wasm`, built by `crates/bex2_wasm/build-runtime.sh`) with
//! `baml_wasm::link`, and runs it through the Node runner
//! (`crates/bex2_wasm/js/run.mjs`) in place of the native executable. The
//! runner mirrors a packed executable's command line, stdout, stderr, and
//! exit code, so the tests' expectations apply unchanged.

#![allow(clippy::disallowed_methods)] // The harness reads its options from the environment.

use std::path::{Path, PathBuf};

use baml_mir_linker::LinkedMirProgram;

/// Whether the e2e tests run on the wasm backend.
pub fn enabled() -> bool {
    std::env::var("BAML_E2E_BACKEND").is_ok_and(|v| v == "wasm")
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .to_path_buf()
}

/// The runtime module: `$BAML_WASM_RUNTIME`, else the full flavour built by
/// `build-runtime.sh`. Like `baml pack --wasm`, it prefers the build with
/// relocation sections (`runtime.relocs.wasm`), so that the tests run
/// programs linked with relocation table roots and static data shaking, as
/// packed programs are.
pub fn runtime_module() -> Vec<u8> {
    let path = std::env::var_os("BAML_WASM_RUNTIME").map_or_else(
        || {
            let target = std::env::var_os("CARGO_TARGET_DIR")
                .map_or_else(|| crates_dir().join("../target"), PathBuf::from);
            let dir = target.join("wasm-runtime/full");
            let relocs = dir.join("runtime.relocs.wasm");
            if relocs.exists() {
                relocs
            } else {
                dir.join("runtime.wasm")
            }
        },
        PathBuf::from,
    );
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "runtime module {} is missing ({e}); build it with crates/bex2_wasm/build-runtime.sh",
            path.display()
        )
    })
}

/// The wasm emitter's form of a native pack mode: each entry point as its
/// index in `funcs`, the exported functions.
fn convert_pack(
    pack: &baml_cranelift::PackMode,
    funcs: &[baml_bcu::FuncId],
) -> baml_wasm::PackMode {
    let index_of = |func: baml_bcu::FuncId| {
        let index = funcs
            .iter()
            .position(|&f| f == func)
            .expect("every pack target is a compile root");
        u32::try_from(index).expect("export count fits u32")
    };
    match pack {
        baml_cranelift::PackMode::Single { func, display_name } => baml_wasm::PackMode::Single {
            func_index: index_of(*func),
            display_name: display_name.clone(),
        },
        baml_cranelift::PackMode::Subcommands(targets) => baml_wasm::PackMode::Subcommands(
            targets
                .iter()
                .map(|t| baml_wasm::PackTargetSpec {
                    func_index: index_of(t.func),
                    display_name: t.display_name.clone(),
                    subcommand_name: t.subcommand_name.clone(),
                })
                .collect(),
        ),
    }
}

/// Compiles `program` with the wasm backend and links it into the runtime
/// module; returns the merged module.
///
/// # Panics
/// If the program does not compile or link.
pub fn compile_and_link(
    program: &LinkedMirProgram,
    roots: &baml_cranelift::CompileRoots,
    pack: Option<&baml_cranelift::PackMode>,
    options: &baml_cranelift::CompileOptions,
) -> Vec<u8> {
    let runtime = runtime_module();
    let info = baml_wasm::link::RuntimeModuleInfo::parse(&runtime).expect("runtime module parses");
    let wasm_options = baml_wasm::CompileOptions {
        opt_level: options.opt_level,
        profile: match options.profile {
            baml_cranelift::RuntimeProfile::Release => baml_wasm::RuntimeProfile::Release,
            baml_cranelift::RuntimeProfile::Checked => baml_wasm::RuntimeProfile::Checked,
        },
        ..baml_wasm::CompileOptions::default()
    };
    let pack = pack.map(|pack| convert_pack(pack, &roots.funcs));
    let roots = baml_wasm::CompileRoots {
        funcs: roots.funcs.clone(),
        types: roots.types.clone(),
        globals: roots.globals.clone(),
    };
    let obj = baml_wasm::compile(program, &roots, pack.as_ref(), info.bases, &wasm_options)
        .unwrap_or_else(|e| panic!("wasm compile failed: {e}"));
    // The link options `baml pack --wasm` uses. Without relocation sections
    // in the runtime module this is the same as the default.
    // `BAML_E2E_KEEP_NAMES=1` keeps the `name` section (for profiling).
    #[allow(clippy::disallowed_methods)] // A test-only debugging switch.
    let link_options = baml_wasm::link::LinkOptions {
        table_roots: baml_wasm::link::TableRoots::Relocations,
        keep_names: std::env::var("BAML_E2E_KEEP_NAMES").is_ok_and(|v| v == "1"),
        ..baml_wasm::link::LinkOptions::default()
    };
    let linked = baml_wasm::link::link(&runtime, &obj.bytes, &link_options)
        .unwrap_or_else(|e| panic!("wasm link failed: {e}"));
    linked.bytes
}

/// Writes `module` to `dir/<name>.wasm` and an executable `dir/<name>` that
/// runs it with the Node runner, with `dir` mounted into the virtual file
/// system (the tests put their input files there); returns the executable's
/// path. With
/// `BAML_E2E_KEEP=<dir>` the module is also copied there for debugging.
pub fn write_executable(dir: &Path, name: &str, module: &[u8]) -> PathBuf {
    if let Some(keep) = std::env::var_os("BAML_E2E_KEEP") {
        let keep = PathBuf::from(keep);
        let _ = std::fs::create_dir_all(&keep);
        let _ = std::fs::write(keep.join(format!("{name}.wasm")), module);
    }
    let wasm = dir.join(format!("{name}.wasm"));
    std::fs::write(&wasm, module).expect("write wasm module");
    let runner = crates_dir().join("bex2_wasm/js/run.mjs");
    let node = std::env::var("NODE").unwrap_or_else(|_| "node".into());
    let script = dir.join(name);
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nBAML_WASM_MOUNT=\"${{BAML_WASM_MOUNT:-{}}}\" exec '{node}' '{}' '{}' \"$@\"\n",
            dir.display(),
            runner.display(),
            wasm.display()
        ),
    )
    .expect("write runner script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod runner script");
    }
    script
}
