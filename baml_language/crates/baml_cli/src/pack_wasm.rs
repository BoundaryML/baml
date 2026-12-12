//! WebAssembly output for `baml pack --wasm`.
//!
//! The pipeline mirrors `--native`: the program is compiled to a
//! `LinkedMirProgram`, then `baml_wasm::compile` emits a program module
//! against the bases of a prebuilt runtime module (`runtime.wasm` from
//! `crates/bex2_wasm/build-runtime.sh`), and `baml_wasm::link` merges the two
//! into one module and removes the runtime code the program cannot reach.
//! The output is `<name>.wasm` and `<name>.mjs`: the host loader
//! (`crates/bex2_wasm/js/loader.mjs`, embedded at build time) followed by a
//! small program wrapper (`pack_wasm.mjs`) that exports a JavaScript API and,
//! run with `node <name>.mjs`, behaves like the natively packed executable.
//!
//! All file-system access stays here; `baml_wasm` is pure.

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::mir::TyTemplate;
use baml_wasm::link::{ImportProblem, LinkError, LinkOptions, LinkedModule, TableRoots};

/// The host loader, embedded so a packed program needs no other file.
const LOADER_JS: &str = include_str!("../../bex2_wasm/js/loader.mjs");
/// The program wrapper appended to the loader.
const WRAPPER_JS: &str = include_str!("pack_wasm.mjs");

/// Environment variable naming the runtime module (a file or a directory).
pub(crate) const WASM_RUNTIME_ENV: &str = "BAML_WASM_RUNTIME";

/// File name of the runtime module linked with `--emit-relocs`.
const RELOCS_FILE: &str = "runtime.relocs.wasm";
/// File name of the stripped runtime module.
const PLAIN_FILE: &str = "runtime.wasm";

/// Which runtime module build to link against.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum WasmFlavor {
    /// Every standard-library module, including `baml.http`, `baml.ws`,
    /// `baml.regex`, `baml.crypto`, `baml.archive`, `baml.csv`, `baml.toml`,
    /// and `baml.yaml`.
    #[default]
    Full,
    /// The standard library without the optional modules that `full` adds.
    Lite,
    /// `full` plus the compiler, for programs that call
    /// `reflect.Package.compile`. Chosen automatically for such programs
    /// when no flavor is named.
    Compiler,
}

impl WasmFlavor {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            WasmFlavor::Full => "full",
            WasmFlavor::Lite => "lite",
            WasmFlavor::Compiler => "compiler",
        }
    }
}

/// Which table slots are roots when tree shaking (`--wasm-table-roots`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum WasmTableRoots {
    /// Relocation information decides, when the runtime module has it.
    #[default]
    Relocs,
    /// Every function in the runtime's table is a root.
    All,
    /// Relocation information decides for code, but all runtime static data
    /// is kept, and every function whose table index it holds is a root.
    RelocsKeepData,
}

/// Standard-library crates that only the `full` runtime flavour contains,
/// with the BAML module that uses each and the `bex2_wasm` cargo feature that
/// adds it.
const OPTIONAL_STD_CRATES: &[(&str, &str, &str)] = &[
    ("std_archive", "baml.archive", "archive"),
    ("std_crypto", "baml.crypto", "crypto"),
    ("std_csv", "baml.csv", "data-formats"),
    ("std_http", "baml.http", "http"),
    ("std_regex", "baml.regex", "regex"),
    ("std_toml", "baml.toml", "data-formats"),
    ("std_ws", "baml.ws", "ws"),
    ("std_yaml", "baml.yaml", "data-formats"),
];

/// A runtime module found by [`resolve_runtime_module`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeModulePath {
    pub(crate) path: PathBuf,
    /// The flavour, when the module was chosen by flavour from a directory.
    /// `None` when a file was named directly.
    pub(crate) flavor: Option<WasmFlavor>,
}

/// Finds the runtime module.
///
/// Resolution order:
/// 1. `--wasm-runtime <PATH>`.
/// 2. `BAML_WASM_RUNTIME` (if non-empty).
/// 3. `<exe_dir>/wasm-runtime/<flavor>/` next to the `baml-cli` executable,
///    then `<exe_dir>/../wasm-runtime/<flavor>/` (the layout
///    `build-runtime.sh` writes in a cargo target directory).
///
/// A path that names a file is used as is. A directory is searched for
/// `<flavor>/runtime.relocs.wasm`, `<flavor>/runtime.wasm`,
/// `runtime.relocs.wasm`, and `runtime.wasm`, in that order; the relocatable
/// variant comes first because it lets the linker remove more code.
pub(crate) fn resolve_runtime_module(
    explicit: Option<&Path>,
    flavor: WasmFlavor,
) -> Result<RuntimeModulePath> {
    let env_val = baml_env::os_var(WASM_RUNTIME_ENV).filter(|v| !v.is_empty());
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    resolve_runtime_module_with(explicit, env_val.as_deref(), exe_dir.as_deref(), flavor)
}

fn resolve_runtime_module_with(
    explicit: Option<&Path>,
    env_val: Option<&OsStr>,
    exe_dir: Option<&Path>,
    flavor: WasmFlavor,
) -> Result<RuntimeModulePath> {
    let named: Option<(PathBuf, String)> = explicit
        .map(|p| (p.to_path_buf(), "--wasm-runtime".to_string()))
        .or_else(|| env_val.map(|v| (PathBuf::from(v), WASM_RUNTIME_ENV.to_string())));
    if let Some((path, source)) = named {
        if path.is_file() {
            return Ok(RuntimeModulePath { path, flavor: None });
        }
        if path.is_dir() {
            let candidates = dir_candidates(&path, flavor);
            if let Some(found) = candidates.iter().find(|c| c.0.is_file()) {
                return Ok(RuntimeModulePath {
                    path: found.0.clone(),
                    flavor: found.1.then_some(flavor),
                });
            }
            anyhow::bail!(
                "no wasm runtime module in `{}` (from `{source}`). Looked for:\n{}\n{}",
                path.display(),
                candidates
                    .iter()
                    .map(|c| format!("  - {}", c.0.display()))
                    .collect::<Vec<_>>()
                    .join("\n"),
                build_hint(flavor),
            );
        }
        anyhow::bail!(
            "wasm runtime module not found at `{}` (from `{source}`). {}",
            path.display(),
            build_hint(flavor)
        );
    }

    let mut searched = vec![format!(
        "environment variable `{WASM_RUNTIME_ENV}` (not set)"
    )];
    if let Some(dir) = exe_dir {
        let mut dirs = vec![dir.join("wasm-runtime").join(flavor.as_str())];
        if let Some(parent) = dir.parent() {
            dirs.push(parent.join("wasm-runtime").join(flavor.as_str()));
        }
        for d in dirs {
            for file in [RELOCS_FILE, PLAIN_FILE] {
                let p = d.join(file);
                if p.is_file() {
                    return Ok(RuntimeModulePath {
                        path: p,
                        flavor: Some(flavor),
                    });
                }
                searched.push(format!("`{}`", p.display()));
            }
        }
    }
    anyhow::bail!(
        "could not locate the `{}` wasm runtime module.\nSearched:\n{}\n{}",
        flavor.as_str(),
        searched
            .iter()
            .map(|s| format!("  - {s}"))
            .collect::<Vec<_>>()
            .join("\n"),
        build_hint(flavor),
    )
}

/// Candidate files in a runtime directory, with whether each was chosen by
/// flavour.
fn dir_candidates(dir: &Path, flavor: WasmFlavor) -> Vec<(PathBuf, bool)> {
    let sub = dir.join(flavor.as_str());
    vec![
        (sub.join(RELOCS_FILE), true),
        (sub.join(PLAIN_FILE), true),
        (dir.join(RELOCS_FILE), false),
        (dir.join(PLAIN_FILE), false),
    ]
}

fn build_hint(flavor: WasmFlavor) -> String {
    format!(
        "Build it with `crates/bex2_wasm/build-runtime.sh --flavor {}` (it writes \
         `target/wasm-runtime/{}/`), or pass its path via `--wasm-runtime <PATH>` or \
         `{WASM_RUNTIME_ENV}=<PATH>`.",
        flavor.as_str(),
        flavor.as_str()
    )
}

/// The user-written Rust crates (`rust "<crate>"` items) among the crates a
/// program needs. The prebuilt runtime modules hold only the standard
/// library's Rust code; a module built with
/// `crates/bex2_wasm/build-user-runtime.sh` also holds these.
pub(crate) fn user_rust_crates(needed: &BTreeSet<String>) -> Vec<&str> {
    needed
        .iter()
        .map(String::as_str)
        .filter(|c| !c.starts_with("std_"))
        .collect()
}

/// Turns a link error into a message that names the BAML feature at fault
/// where it can.
pub(crate) fn explain_link_error(
    err: &LinkError,
    needed: &BTreeSet<String>,
    runtime: &RuntimeModulePath,
) -> anyhow::Error {
    let LinkError::Imports(list) = err else {
        return anyhow!("wasm link failed: {err}");
    };
    let missing_natives: Vec<&str> = list
        .iter()
        .filter(|u| u.problem == ImportProblem::NotExported && u.name.starts_with("__baml_rust_"))
        .map(|u| u.name.as_str())
        .collect();
    if missing_natives.is_empty() {
        return anyhow!(
            "wasm link failed: the program module does not match the runtime module `{}` \
             (built from a different version of BAML?): {err}",
            runtime.path.display()
        );
    }
    let user = user_rust_crates(needed);
    if !user.is_empty() {
        let list = user
            .iter()
            .map(|c| format!("`rust \"{c}\"`"))
            .collect::<Vec<_>>()
            .join(", ");
        let crates = user
            .iter()
            .map(|c| format!("--crate <path to {c}>"))
            .collect::<Vec<_>>()
            .join(" ");
        return anyhow!(
            "cannot pack this program for WebAssembly with the wasm runtime module `{}`: it \
             calls user-written Rust functions ({list}), which that module does not contain. \
             There is no object-level linker for wasm, so the Rust crates must be built into \
             the runtime module: run `crates/bex2_wasm/build-user-runtime.sh {crates} --out \
             <DIR>` and pack with `--wasm-runtime <DIR>`, or use `baml pack --native`.",
            runtime.path.display()
        );
    }
    let optional: Vec<&(&str, &str, &str)> = OPTIONAL_STD_CRATES
        .iter()
        .filter(|(c, _, _)| needed.contains(*c))
        .collect();
    let which = match runtime.flavor {
        Some(f) => format!("the `{}` wasm runtime module", f.as_str()),
        None => format!("the wasm runtime module `{}`", runtime.path.display()),
    };
    let mut msg = String::new();
    if optional.is_empty() {
        let _ = write!(
            msg,
            "{which} does not provide {} native function(s) the program uses",
            missing_natives.len()
        );
    } else {
        let modules = optional
            .iter()
            .map(|(_, m, _)| format!("`{m}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let features: BTreeSet<&str> = optional.iter().map(|(_, _, f)| *f).collect();
        let _ = write!(
            msg,
            "the program uses {modules}, which {which} does not include"
        );
        if runtime.flavor == Some(WasmFlavor::Lite) {
            msg.push_str(". Pack with `--wasm-flavor full`");
        } else {
            let _ = write!(
                msg,
                ". Use a runtime module built with `crates/bex2_wasm/build-runtime.sh --features {}` \
                 or `--flavor full`",
                features.into_iter().collect::<Vec<_>>().join(",")
            );
        }
    }
    msg.push_str(".\nUnresolved imports:");
    for name in missing_natives.iter().take(8) {
        let _ = write!(msg, "\n  - {name}");
    }
    if missing_natives.len() > 8 {
        let _ = write!(msg, "\n  - ... and {} more", missing_natives.len() - 8);
    }
    anyhow!(msg)
}

/// Link options for `baml pack --wasm`. `features` names the runtime's
/// feature exports (`baml_feature_<name>`) the program needs; the others are
/// dropped, which lets the linker remove the subsystems they keep.
/// `runtime_compile` also keeps every export a module compiled at run time
/// (`reflect.Package.compile`) imports.
pub(crate) fn link_options(
    keep_names: bool,
    tree_shake: bool,
    roots: WasmTableRoots,
    features: &[&str],
    runtime_compile: bool,
) -> LinkOptions {
    let mut exports = baml_wasm::link::ExportFilter::with_features(features.iter().copied());
    if runtime_compile {
        // Modules instantiated at run time import these from the linked
        // module (`ExportFilter::for_runtime_compile`).
        let dynamic = baml_wasm::link::ExportFilter::for_runtime_compile();
        for name in dynamic.names {
            if !exports.names.contains(&name) {
                exports.names.push(name);
            }
        }
        for prefix in dynamic.prefixes {
            if prefix != baml_wasm::link::FEATURE_PREFIX && !exports.prefixes.contains(&prefix) {
                exports.prefixes.push(prefix);
            }
        }
    }
    LinkOptions {
        exports,
        tree_shake,
        table_roots: match roots {
            WasmTableRoots::Relocs => TableRoots::Relocations,
            WasmTableRoots::All => TableRoots::AllSlots,
            WasmTableRoots::RelocsKeepData => TableRoots::RelocationsKeepData,
        },
        keep_names,
        ..LinkOptions::default()
    }
}

/// The two output paths for `-o`/the default basename: `<stem>.wasm` and
/// `<stem>.mjs`. An `.mjs`, `.js`, or `.wasm` extension on `output` is
/// replaced; any other name gets both extensions appended.
pub(crate) fn output_paths(output: &Path) -> (PathBuf, PathBuf) {
    let stem = match output.extension().and_then(OsStr::to_str) {
        Some("mjs" | "js" | "wasm") => output.with_extension(""),
        _ => output.to_path_buf(),
    };
    let with = |ext: &str| {
        let mut s: OsString = stem.clone().into_os_string();
        s.push(".");
        s.push(ext);
        PathBuf::from(s)
    };
    (with("wasm"), with("mjs"))
}

/// One entry point, as `programInfo.entryPoints` describes it.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EntryPointInfo {
    /// The name `call` takes (the export-table name).
    pub(crate) name: String,
    pub(crate) display_name: String,
    pub(crate) subcommand: Option<String>,
    /// The function's doc comment, shown by `--help`.
    pub(crate) doc: Option<String>,
    pub(crate) params: Vec<ParamInfo>,
}

/// One parameter of an entry point.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ParamInfo {
    pub(crate) name: String,
    pub(crate) required: bool,
    /// The type as the packed executable's `--help` names it
    /// ([`describe_type`]).
    #[serde(rename = "type")]
    pub(crate) ty: &'static str,
    /// Whether a bare `--name` sets the parameter to `true` (a `bool` or
    /// optional `bool` parameter).
    pub(crate) flag: bool,
}

/// The type name `--help` shows for a parameter, as
/// `bex2_runtime::cli_entry::describe_type` names the realized type.
pub(crate) fn describe_type(ty: &TyTemplate) -> &'static str {
    match ty {
        TyTemplate::Null => "null",
        TyTemplate::Bool => "bool",
        TyTemplate::Int => "int",
        TyTemplate::Float => "float",
        TyTemplate::String => "string",
        TyTemplate::Uint8Array => "uint8array",
        TyTemplate::Bigint => "bigint",
        TyTemplate::Class(..) => "json-object",
        TyTemplate::Enum(..) | TyTemplate::EnumVariant(..) => "enum",
        TyTemplate::Interface(..) => "interface",
        TyTemplate::List(..) => "json-array",
        TyTemplate::Map { .. } => "json-map",
        TyTemplate::Tuple(..) => "json-tuple",
        TyTemplate::Union(_) => {
            let members = union_members(ty);
            if members.len() == 2 && members.iter().any(|m| matches!(m, TyTemplate::Null)) {
                "optional"
            } else {
                "union"
            }
        }
        TyTemplate::Literal(..) => "literal",
        TyTemplate::Function { .. } => "function",
        TyTemplate::Future(..) => "future",
        TyTemplate::Never => "never",
        TyTemplate::Type => "type",
        TyTemplate::TypeArgRef(_) | TyTemplate::AssociatedTypeProjection { .. } => "any",
        TyTemplate::Unknown
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::TypeAlias(_) => "json",
    }
}

/// Whether a bare `--name` sets the parameter to `true`.
pub(crate) fn is_bool_flag(ty: &TyTemplate) -> bool {
    match ty {
        TyTemplate::Bool => true,
        TyTemplate::Union(_) => {
            let members = union_members(ty);
            let non_null: Vec<&TyTemplate> = members
                .into_iter()
                .filter(|m| !matches!(m, TyTemplate::Null))
                .collect();
            non_null.len() == 1 && is_bool_flag(non_null[0])
        }
        _ => false,
    }
}

/// The distinct members of a union, with nested unions flattened.
fn union_members(ty: &TyTemplate) -> Vec<&TyTemplate> {
    fn go<'a>(ty: &'a TyTemplate, out: &mut Vec<&'a TyTemplate>) {
        if let TyTemplate::Union(members) = ty {
            for m in members {
                go(m, out);
            }
        } else if !out.contains(&ty) {
            out.push(ty);
        }
    }
    let mut out = Vec::new();
    go(ty, &mut out);
    out
}

/// `programInfo` of the generated module.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgramInfo {
    /// The program name used in usage messages (what the native executable
    /// bakes into its dispatch table).
    pub(crate) name: String,
    /// `single` or `subcommands`.
    pub(crate) mode: &'static str,
    /// The module file name relative to the `.mjs`, or `None` when embedded.
    pub(crate) wasm: Option<String>,
    pub(crate) entry_points: Vec<EntryPointInfo>,
}

/// Renders the `.mjs`: the loader, then the wrapper with the program
/// description and (when `embedded` is given) the module in base64.
pub(crate) fn render_mjs(info: &ProgramInfo, embedded: Option<&[u8]>) -> Result<String> {
    let program_json =
        serde_json::to_string_pretty(info).context("failed to serialize program description")?;
    let wasm_js = match embedded {
        Some(bytes) => format!("\"{}\"", base64_encode(bytes)),
        None => "null".to_string(),
    };
    let wrapper = WRAPPER_JS
        .replacen("/*@PROGRAM@*/", &program_json, 1)
        .replacen("/*@WASM_BASE64@*/", &wasm_js, 1);
    let mut out = String::with_capacity(LOADER_JS.len() + wrapper.len() + 256);
    // The hashbang lets `./<name>.mjs` run directly; engines that support ES
    // modules accept it as the first line.
    out.push_str("#!/usr/bin/env node\n// Generated by `baml pack --wasm`. Do not edit.\n\n");
    out.push_str(LOADER_JS);
    if !LOADER_JS.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&wrapper);
    Ok(out)
}

/// Standard base64 with padding.
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Size of `bytes` compressed with gzip at the best compression level (what
/// `gzip -9` gives, give or take header bytes).
pub(crate) fn gzip_size(bytes: &[u8]) -> Result<usize> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(bytes).context("gzip")?;
    Ok(enc.finish().context("gzip")?.len())
}

/// Writes `bytes` to `path` through a temporary file in the same directory,
/// so a failed write never leaves a partial file at `path`. `mode` is the
/// Unix permission bits of the result.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            fs::create_dir_all(p)
                .with_context(|| format!("failed to create output directory {}", p.display()))?;
            p
        }
        _ => Path::new("."),
    };
    let mut tmp = tempfile::Builder::new()
        .prefix(".baml-pack-")
        .tempfile_in(dir)
        .with_context(|| format!("failed to create a temporary file in {}", dir.display()))?;
    tmp.write_all(bytes)
        .with_context(|| format!("failed to write {}", path.display()))?;
    tmp.as_file()
        .sync_all()
        .with_context(|| format!("failed to write {}", path.display()))?;
    // Temporary files are created private (0600); give the output the
    // permissions of an ordinary file.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))
            .with_context(|| format!("failed to set permissions on {}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    tmp.persist(path)
        .map_err(|e| anyhow!("failed to install {}: {}", path.display(), e.error))?;
    Ok(())
}

/// Formats `n` with thousands separators.
pub(crate) fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// The size summary printed after a successful pack.
pub(crate) fn size_summary(
    linked: &LinkedModule,
    gzip: usize,
    program_bytes: usize,
    runtime: &RuntimeModulePath,
) -> Vec<String> {
    let s = &linked.stats;
    let roots = if s.used_relocations {
        let data = if s.used_data_symbols {
            format!(
                "; runtime data {} of {} bytes stored",
                group(s.runtime_data_bytes_after),
                group(s.runtime_data_bytes_before)
            )
        } else {
            String::new()
        };
        format!(
            "relocation table roots, {} table slots cleared{data}",
            group(s.table_slots_cleared as usize)
        )
    } else {
        "all table slots kept".to_string()
    };
    let runtime_desc = match runtime.flavor {
        Some(f) => format!("`{}` runtime", f.as_str()),
        None => "runtime".to_string(),
    };
    vec![
        format!(
            "module {} bytes ({} gzipped); program module {} bytes, {} {} bytes",
            group(linked.bytes.len()),
            group(gzip),
            group(program_bytes),
            runtime_desc,
            group(s.runtime_bytes),
        ),
        format!(
            "functions: {} kept, {} removed of {}; {roots}",
            group(s.functions_after as usize),
            group(s.functions_removed as usize),
            group(s.functions_before as usize),
        ),
    ]
}

/// The feature export of a runtime module that contains the compiler.
pub(crate) const COMPILER_FEATURE: &str = "compiler";

/// Fails if `info` describes a runtime module without the compiler, which a
/// program that calls `reflect.Package.compile` needs.
pub(crate) fn check_runtime_has_compiler(
    info: &baml_wasm::link::RuntimeModuleInfo,
    runtime: &RuntimeModulePath,
) -> Result<()> {
    let export = format!("{}{COMPILER_FEATURE}", baml_wasm::link::FEATURE_PREFIX);
    if info.functions.contains_key(&export) {
        return Ok(());
    }
    anyhow::bail!(
        "the program calls `reflect.Package.compile`, which needs a wasm runtime module that \
         contains the compiler, and `{}` does not. Pack with `--wasm-flavor compiler` (build it \
         with `crates/bex2_wasm/build-runtime.sh --flavor compiler`).",
        runtime.path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"\0asm").unwrap();
    }

    #[test]
    fn runtime_module_resolution_order() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("bin");
        fs::create_dir_all(&exe).unwrap();

        // Nothing anywhere: the error lists what was searched and how to build.
        let err = resolve_runtime_module_with(None, None, Some(&exe), WasmFlavor::Lite)
            .unwrap_err()
            .to_string();
        assert!(err.contains("`lite` wasm runtime module"), "{err}");
        assert!(err.contains("BAML_WASM_RUNTIME"), "{err}");
        assert!(err.contains("build-runtime.sh --flavor lite"), "{err}");
        // Paths print with the platform's separator.
        assert!(
            err.replace('\\', "/")
                .contains("wasm-runtime/lite/runtime.relocs.wasm"),
            "{err}"
        );

        // The cargo target layout above the executable.
        let target_plain = tmp.path().join("wasm-runtime/full/runtime.wasm");
        touch(&target_plain);
        let found = resolve_runtime_module_with(None, None, Some(&exe), WasmFlavor::Full).unwrap();
        assert_eq!(found.path, target_plain);
        assert_eq!(found.flavor, Some(WasmFlavor::Full));

        // Next to the executable wins, and the relocatable variant first.
        let sibling = exe.join("wasm-runtime/full/runtime.relocs.wasm");
        touch(&sibling);
        let found = resolve_runtime_module_with(None, None, Some(&exe), WasmFlavor::Full).unwrap();
        assert_eq!(found.path, sibling);

        // The environment variable beats discovery; a file is used as is.
        let env_file = tmp.path().join("custom.wasm");
        touch(&env_file);
        let found = resolve_runtime_module_with(
            None,
            Some(env_file.as_os_str()),
            Some(&exe),
            WasmFlavor::Full,
        )
        .unwrap();
        assert_eq!(found.path, env_file);
        assert_eq!(found.flavor, None);

        // The flag beats the environment variable; a directory is searched
        // by flavour, then flat.
        let dir = tmp.path().join("rt");
        touch(&dir.join("runtime.wasm"));
        let found = resolve_runtime_module_with(
            Some(&dir),
            Some(env_file.as_os_str()),
            Some(&exe),
            WasmFlavor::Lite,
        )
        .unwrap();
        assert_eq!(found.path, dir.join("runtime.wasm"));
        assert_eq!(found.flavor, None);
        touch(&dir.join("lite/runtime.wasm"));
        let found = resolve_runtime_module_with(Some(&dir), None, None, WasmFlavor::Lite).unwrap();
        assert_eq!(found.path, dir.join("lite/runtime.wasm"));
        assert_eq!(found.flavor, Some(WasmFlavor::Lite));

        // A missing explicit path is an error naming its source.
        let err = resolve_runtime_module_with(
            Some(&tmp.path().join("nope.wasm")),
            None,
            Some(&exe),
            WasmFlavor::Full,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("--wasm-runtime"), "{err}");
        let err = resolve_runtime_module_with(
            None,
            Some(OsStr::new("/nonexistent/rt")),
            Some(&exe),
            WasmFlavor::Full,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("BAML_WASM_RUNTIME"), "{err}");

        // An empty directory lists the files it looked for.
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        let err = resolve_runtime_module_with(Some(&empty), None, None, WasmFlavor::Full)
            .unwrap_err()
            .to_string();
        assert!(
            err.replace('\\', "/").contains("full/runtime.relocs.wasm"),
            "{err}"
        );
    }

    #[test]
    fn user_rust_crates_are_the_non_std_ones() {
        let mut needed: BTreeSet<String> = ["std_fs", "std_http"].map(String::from).into();
        assert!(user_rust_crates(&needed).is_empty());
        needed.insert("fast".into());
        assert_eq!(user_rust_crates(&needed), ["fast"]);
    }

    #[test]
    fn output_paths_replace_known_extensions() {
        assert_eq!(
            output_paths(Path::new("out/calc")),
            (
                PathBuf::from("out/calc.wasm"),
                PathBuf::from("out/calc.mjs")
            )
        );
        assert_eq!(
            output_paths(Path::new("calc.mjs")),
            (PathBuf::from("calc.wasm"), PathBuf::from("calc.mjs"))
        );
        assert_eq!(
            output_paths(Path::new("calc.wasm")),
            (PathBuf::from("calc.wasm"), PathBuf::from("calc.mjs"))
        );
        assert_eq!(
            output_paths(Path::new("my.tool")),
            (PathBuf::from("my.tool.wasm"), PathBuf::from("my.tool.mjs"))
        );
    }

    #[test]
    fn base64_matches_reference_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(input.as_bytes()), expected);
        }
        assert_eq!(base64_encode(&[0xff, 0xfe, 0xfd]), "//79");
    }

    #[test]
    fn link_errors_name_the_missing_feature() {
        use baml_wasm::link::UnresolvedImport;
        let err = LinkError::Imports(vec![UnresolvedImport {
            module: "env".into(),
            name: "__baml_rust_M_4_baml_4_http_5_fetch".into(),
            expected: "function (i32) -> ()".into(),
            problem: ImportProblem::NotExported,
        }]);
        let needed: BTreeSet<String> = ["std_http", "std_core"].map(String::from).into();
        let lite = RuntimeModulePath {
            path: PathBuf::from("/rt/lite/runtime.wasm"),
            flavor: Some(WasmFlavor::Lite),
        };
        let msg = explain_link_error(&err, &needed, &lite).to_string();
        assert!(msg.contains("`baml.http`"), "{msg}");
        assert!(msg.contains("`lite` wasm runtime module"), "{msg}");
        assert!(msg.contains("--wasm-flavor full"), "{msg}");
        assert!(msg.contains("__baml_rust_M_4_baml_4_http_5_fetch"), "{msg}");

        let file = RuntimeModulePath {
            path: PathBuf::from("/rt/custom.wasm"),
            flavor: None,
        };
        let msg = explain_link_error(&err, &needed, &file).to_string();
        assert!(msg.contains("/rt/custom.wasm"), "{msg}");
        assert!(msg.contains("--features http"), "{msg}");
    }

    #[test]
    fn link_errors_name_the_websocket_feature() {
        use baml_wasm::link::UnresolvedImport;
        let err = LinkError::Imports(vec![UnresolvedImport {
            module: "env".into(),
            name: "__baml_rust_F_4_baml_1_2_ws_9__uconnect".into(),
            expected: "function (i32, i32) -> (i32)".into(),
            problem: ImportProblem::NotExported,
        }]);
        let needed: BTreeSet<String> = ["std_ws", "std_core"].map(String::from).into();
        let lite = RuntimeModulePath {
            path: PathBuf::from("/rt/lite/runtime.wasm"),
            flavor: Some(WasmFlavor::Lite),
        };
        let msg = explain_link_error(&err, &needed, &lite).to_string();
        assert!(msg.contains("`baml.ws`"), "{msg}");
        assert!(msg.contains("--wasm-flavor full"), "{msg}");
        let file = RuntimeModulePath {
            path: PathBuf::from("/rt/custom.wasm"),
            flavor: None,
        };
        let msg = explain_link_error(&err, &needed, &file).to_string();
        assert!(msg.contains("--features ws"), "{msg}");
    }

    #[test]
    fn group_inserts_separators() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1,000");
        assert_eq!(group(4_354_922), "4,354,922");
    }
}
