//! WebAssembly packaging, `.d.mts` emission, staged atomic publishing,
//! and Node CLI execution for `baml build/run --wasm` and `baml test --recipe node-wasm`.

#![allow(clippy::print_stderr)]

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::mir::{RealizedTy, StructuralInterface, TyTemplate};
use baml_cranelift::{CompileRoots, PackMode as NativePackMode};
use baml_db::{ProjectDatabase, SourceRoot};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use base64::Engine as _;
use flate2::{Compression, write::GzEncoder};

use crate::{
    native_build::NativeBuildProfile, native_link::WASM_TARGET_TRIPLE,
    pack_command::NativeBuildFlags, reporter::Reporter,
};

/// Embedded pure browser/bundler ESM host loader (`crates/bex2_wasm/js/loader.mjs`).
pub(crate) const LOADER_MJS: &str = include_str!("../../bex2_wasm/js/loader.mjs");

/// Embedded shared Node 22+ CLI runner (`crates/bex2_wasm/js/run-node.mjs`).
pub(crate) const RUN_NODE_MJS: &str = include_str!("../../bex2_wasm/js/run-node.mjs");

/// Converts a `baml_cranelift::PackMode` into `baml_wasm::PackMode` by mapping
/// each `FuncId` to its index in `roots.funcs`.
pub(crate) fn convert_pack_mode(
    roots: &CompileRoots,
    mode: &NativePackMode,
) -> Result<baml_wasm::PackMode> {
    let index_of = |fid: baml_bcu::FuncId| -> Result<u32> {
        let pos = roots
            .funcs
            .iter()
            .position(|&f| f == fid)
            .ok_or_else(|| anyhow!("pack target FuncId({}) not present in roots", fid.raw()))?;
        Ok(u32::try_from(pos).expect("root function index fits u32"))
    };
    match mode {
        NativePackMode::Single { func, display_name } => Ok(baml_wasm::PackMode::Single {
            func_index: index_of(*func)?,
            display_name: display_name.clone(),
        }),
        NativePackMode::Subcommands(targets) => {
            let mut out = Vec::with_capacity(targets.len());
            for t in targets {
                out.push(baml_wasm::PackTargetSpec {
                    func_index: index_of(t.func)?,
                    display_name: t.display_name.clone(),
                    subcommand_name: t.subcommand_name.clone(),
                });
            }
            Ok(baml_wasm::PackMode::Subcommands(out))
        }
    }
}

/// Creates a unique staging file in `parent` using the OS kernel's native
/// `open(O_CREAT | O_EXCL, mode)` umask filtering (`0o777` for executables,
/// `0o666` for regular files) so restrictive process umasks (e.g. `077`) are
/// always honored without ever broadening permissions via `chmod`.
pub(crate) fn create_umask_temp_file(
    parent: &Path,
    prefix: &str,
    suffix: &str,
    executable: bool,
) -> Result<(fs::File, tempfile::TempPath)> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let base_ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);

    for _ in 0..64 {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!("{prefix}{pid}-{:x}-{n}{suffix}", base_ns ^ (n << 16));
        let path = parent.join(name);
        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(if executable { 0o777 } else { 0o666 });
        }
        let _ = executable;
        match opts.open(&path) {
            Ok(file) => {
                let tp = tempfile::TempPath::try_from_path(&path).with_context(|| {
                    format!("failed to register staging temp path {}", path.display())
                })?;
                return Ok((file, tp));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("failed to create staging file in {}", parent.display())
                });
            }
        }
    }
    anyhow::bail!(
        "failed to allocate unique staging filename in {}",
        parent.display()
    )
}

pub(crate) fn stage_temp_file(
    parent: &Path,
    contents: &[u8],
    executable: bool,
) -> Result<tempfile::TempPath> {
    let (mut file, temp_path) = create_umask_temp_file(parent, ".baml-stage-", ".tmp", executable)?;
    file.write_all(contents)
        .with_context(|| format!("failed to write staging file in {}", parent.display()))?;
    file.flush()?;
    drop(file);
    Ok(temp_path)
}

/// Stable 64-bit FNV-1a hash used to keep publish lock filenames short and
/// bounded regardless of output stem length (avoiding `ENAMETOOLONG` on
/// 255-byte component filesystems).
/// Publishes a group of staged files into their final destinations atomically
/// with rollback and cross-process serialization: a single exclusive lock file
/// per output directory prevents overlapping `pack --wasm` writers (including
/// case-variant filenames such as `Tool.mjs` and `tool.mjs` on case-insensitive
/// filesystems) from interleaving companions from different generations, and if
/// any companion cannot be installed (e.g. a directory occupies its target
/// path), previously published companions are restored.
fn lock_pack_output_dir(parent: &Path) -> Result<fs::File> {
    let lock_path = parent.join(".baml-pack-wasm.lock");
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open publish lock {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("failed to acquire publish lock {}", lock_path.display()))?;
    Ok(lock_file)
}

pub(crate) fn publish_staged_files(
    parent: &Path,
    items: Vec<(PathBuf, tempfile::TempPath)>,
) -> Result<()> {
    let _lock_file = lock_pack_output_dir(parent)?;

    // Reject directory collisions before mutating any final path.
    for (dst, _) in &items {
        if dst.is_dir() {
            anyhow::bail!(
                "cannot overwrite directory at output path {}",
                dst.display()
            );
        }
    }
    // Keep track of (dst, optional backup path) for rollback without ever
    // removing an existing file or symlink before its replacement is atomically
    // renamed over it.
    let mut published: Vec<(PathBuf, Option<PathBuf>)> = Vec::with_capacity(items.len());
    let mut backups_to_clean: Vec<PathBuf> = Vec::new();
    let result: Result<()> = (|| {
        for (dst, staged) in items {
            let backup = match fs::symlink_metadata(&dst) {
                Ok(meta) => {
                    let b = tempfile::Builder::new()
                        .prefix(".baml-backup-")
                        .tempfile_in(parent)
                        .with_context(|| {
                            format!("failed to create backup slot in {}", parent.display())
                        })?
                        .into_temp_path();
                    let b_path = b.to_path_buf();
                    drop(b);
                    #[cfg(unix)]
                    if meta.file_type().is_symlink() {
                        let target = fs::read_link(&dst).with_context(|| {
                            format!("failed to read existing symlink {}", dst.display())
                        })?;
                        // Materialize the backup symlink in `parent` upfront so
                        // rollback can atomically rename it over `dst` without
                        // unlinking `dst` first.
                        std::os::unix::fs::symlink(&target, &b_path).with_context(|| {
                            format!(
                                "failed to back up existing symlink {} before replacing",
                                dst.display()
                            )
                        })?;
                    } else if fs::hard_link(&dst, &b_path).is_err() {
                        if let Err(e) = fs::copy(&dst, &b_path) {
                            let _ = fs::remove_file(&b_path);
                            return Err(e).with_context(|| {
                                format!(
                                    "failed to back up existing {} before replacing",
                                    dst.display()
                                )
                            });
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = meta;
                        if fs::hard_link(&dst, &b_path).is_err() {
                            if let Err(e) = fs::copy(&dst, &b_path) {
                                let _ = fs::remove_file(&b_path);
                                return Err(e).with_context(|| {
                                    format!(
                                        "failed to back up existing {} before replacing",
                                        dst.display()
                                    )
                                });
                            }
                        }
                    }
                    backups_to_clean.push(b_path.clone());
                    Some(b_path)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(anyhow!(
                        "failed to inspect existing output {}: {e}",
                        dst.display()
                    ));
                }
            };
            if let Err(e) = staged.persist(&dst) {
                return Err(anyhow!("failed to persist {}: {}", dst.display(), e.error));
            }
            published.push((dst, backup));
        }
        Ok(())
    })();

    if let Err(err) = result {
        let mut preserved_backups = std::collections::HashSet::new();
        let mut failed_restores = Vec::new();
        for (dst, backup) in published.into_iter().rev() {
            match backup {
                Some(b_path) => {
                    // Atomically replace `dst` with its backup file or symlink
                    // without exposing an ENOENT window to concurrent readers.
                    // If restore fails, retain the backup file and report it.
                    if let Err(re) = fs::rename(&b_path, &dst) {
                        failed_restores.push(format!(
                            "{} (backup retained at {}): {re}",
                            dst.display(),
                            b_path.display()
                        ));
                        preserved_backups.insert(b_path);
                    }
                }
                None => {
                    let _ = fs::remove_file(&dst);
                }
            }
        }
        for b_path in backups_to_clean {
            if !preserved_backups.contains(&b_path) {
                let _ = fs::remove_file(b_path);
            }
        }
        if !failed_restores.is_empty() {
            return Err(anyhow!(
                "{err}; rollback failed to restore {}",
                failed_restores.join("; ")
            ));
        }
        return Err(err);
    }
    for b_path in backups_to_clean {
        let _ = fs::remove_file(b_path);
    }
    Ok(())
}

/// Atomically installs a staged file at `dst` ONLY if `dst` does not already
/// exist (`persist_noclobber`), under the per-directory lock. Returns `Ok(true)`
/// when the file was newly created, or `Ok(false)` when `dst` already existed
/// (leaving the existing file untouched).
pub(crate) fn publish_staged_file_if_absent(
    parent: &Path,
    dst: &Path,
    staged: tempfile::TempPath,
) -> Result<bool> {
    let _dir_lock = lock_pack_output_dir(parent)?;
    match staged.persist_noclobber(dst) {
        Ok(()) => Ok(true),
        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(anyhow!(
            "failed to install starter file {}: {}",
            dst.display(),
            err.error
        )),
    }
}

/// Outcome of `baml build --wasm`.
pub(crate) struct WasmPackOutcome {
    pub(crate) entrypoint_mjs: PathBuf,
    pub(crate) wasm_path: Option<PathBuf>,
    pub(crate) compiler_wasm_path: Option<PathBuf>,
    pub(crate) dts_path: PathBuf,
    pub(crate) size_bytes: u64,
}

/// Outcome of raw `.wasm`-only emission (`baml build --target wasm32-unknown-unknown`).
pub(crate) struct RawWasmPackOutcome {
    pub(crate) wasm_path: PathBuf,
    pub(crate) size_bytes: u64,
}

/// Builds and emits only a standalone `.wasm` binary (no JS loader, no `.d.mts`,
/// no recipe scaffolding), for `baml build --target wasm32-unknown-unknown`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pack_raw_wasm(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    pack_mode: Option<&NativePackMode>,
    output_path: &Path,
    run_wasm_opt: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<RawWasmPackOutcome> {
    validate_wasm_export_signatures(linked, roots)?;
    let wasm_pack_mode = pack_mode
        .map(|pm| convert_pack_mode(roots, pm))
        .transpose()?;

    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;

    let (staged_wasm_file, staged_wasm_path) =
        create_umask_temp_file(parent, ".baml-pack-wasm-", ".wasm", false)?;
    drop(staged_wasm_file);

    let config =
        native_flags.build_config(WASM_TARGET_TRIPLE, NativeBuildProfile::Release, reporter);
    crate::native_build::build_wasm_linked_module(
        db,
        root,
        linked,
        roots,
        wasm_pack_mode.as_ref(),
        &staged_wasm_path,
        &config,
        run_wasm_opt,
    )?;

    let size_bytes = fs::metadata(&staged_wasm_path)
        .map(|m| m.len())
        .unwrap_or(0);
    publish_staged_files(parent, vec![(output_path.to_path_buf(), staged_wasm_path)])?;

    Ok(RawWasmPackOutcome {
        wasm_path: output_path.to_path_buf(),
        size_bytes,
    })
}

/// Builds and emits packed WebAssembly artifacts:
/// - Default (`embed == false`): `<stem>.wasm`, `<stem>.mjs` (pure ESM + Node CLI footer), `<stem>.d.mts`
/// - Embedded (`embed == true`): single self-contained `<stem>.mjs` (gzipped wasm decoded via `DecompressionStream("gzip")` + Node `Buffer.from`) and `<stem>.d.mts`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pack_wasm_artifacts(
    db: &ProjectDatabase,
    root: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    pack_mode: Option<&NativePackMode>,
    output_base: &Path,
    prog_name: &str,
    embed: bool,
    run_wasm_opt: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<WasmPackOutcome> {
    validate_wasm_export_signatures(linked, roots)?;
    let wasm_pack_mode = pack_mode
        .map(|pm| convert_pack_mode(roots, pm))
        .transpose()?;

    let (mjs_path, dts_path, wasm_path) = derive_wasm_output_paths(output_base);

    let parent = mjs_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;

    // Always stage the linked wasm into a umask-respecting temp file in `parent`
    // first so we never overwrite an existing package before all companions are staged.
    let (staged_wasm_file, staged_wasm_path) =
        create_umask_temp_file(parent, ".baml-pack-wasm-", ".wasm", false)?;
    drop(staged_wasm_file);

    let config =
        native_flags.build_config(WASM_TARGET_TRIPLE, NativeBuildProfile::Release, reporter);
    crate::native_build::build_wasm_linked_module(
        db,
        root,
        linked,
        roots,
        wasm_pack_mode.as_ref(),
        &staged_wasm_path,
        &config,
        run_wasm_opt,
    )?;

    let supports_runtime_compile = baml_wasm::reaches_runtime_compile(linked, roots);
    let compiler_sidecar = if supports_runtime_compile && !embed {
        let compiler_src = crate::native_link::resolve_wasm_compiler()?;
        let compiler_bytes = fs::read(&compiler_src).with_context(|| {
            format!(
                "failed to read wasm compiler sidecar {}",
                compiler_src.display()
            )
        })?;
        let compiler_dst = derive_wasm_compiler_path(output_base);
        let compiler_filename = compiler_dst
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| {
                anyhow!(
                    "invalid wasm compiler output filename: {}",
                    compiler_dst.display()
                )
            })?
            .to_string();
        let staged_compiler = stage_temp_file(parent, &compiler_bytes, false)?;
        Some((compiler_dst, compiler_filename, staged_compiler))
    } else {
        None
    };

    let mjs_source = if embed {
        let wasm_bytes = fs::read(&staged_wasm_path)
            .with_context(|| format!("failed to read {}", staged_wasm_path.display()))?;
        let mut gz = GzEncoder::new(Vec::new(), Compression::best());
        gz.write_all(&wasm_bytes)?;
        let gz_bytes = gz.finish()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&gz_bytes);
        render_embedded_mjs(prog_name, &b64, supports_runtime_compile)
    } else {
        let wasm_filename = wasm_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow!("invalid wasm output filename: {}", wasm_path.display()))?;
        render_sidecar_mjs(
            prog_name,
            wasm_filename,
            supports_runtime_compile,
            compiler_sidecar.as_ref().map(|(_, name, _)| name.as_str()),
        )
    };

    let dts_source = generate_dts(linked, roots);
    let staged_mjs = stage_temp_file(parent, mjs_source.as_bytes(), true)?;
    let staged_dts = stage_temp_file(parent, dts_source.as_bytes(), false)?;

    // Measure this invocation's staged files BEFORE releasing them to publication
    // so an overlapping writer cannot affect the size reported by this build.
    let mjs_len = fs::metadata(&staged_mjs).map(|m| m.len()).unwrap_or(0);
    let wasm_len = if embed {
        0
    } else {
        fs::metadata(&staged_wasm_path)
            .map(|m| m.len())
            .unwrap_or(0)
    };
    let size_bytes = mjs_len + wasm_len;

    let mut to_publish = Vec::with_capacity(4);
    if !embed {
        to_publish.push((wasm_path.clone(), staged_wasm_path));
    } else {
        drop(staged_wasm_path);
    }
    let compiler_wasm_path = compiler_sidecar.as_ref().map(|(dst, _, _)| dst.clone());
    if let Some((compiler_dst, _, staged_compiler)) = compiler_sidecar {
        to_publish.push((compiler_dst, staged_compiler));
    }
    to_publish.push((mjs_path.clone(), staged_mjs));
    to_publish.push((dts_path.clone(), staged_dts));
    publish_staged_files(parent, to_publish)?;

    Ok(WasmPackOutcome {
        entrypoint_mjs: mjs_path,
        wasm_path: (!embed).then_some(wasm_path),
        compiler_wasm_path,
        dts_path,
        size_bytes,
    })
}

/// Safely renders the standalone `.mjs` wrapper for a sidecar `.wasm` file
/// without chained `.replacen()` template injection.
fn render_sidecar_mjs(
    prog_name: &str,
    wasm_filename: &str,
    supports_runtime_compile: bool,
    compiler_filename: Option<&str>,
) -> String {
    let prog_json = serde_json::to_string(prog_name).expect("string serializes to JSON");
    let wasm_file_json = serde_json::to_string(wasm_filename).expect("string serializes to JSON");
    let compiler_file_json = match compiler_filename {
        Some(name) => serde_json::to_string(name).expect("string serializes to JSON"),
        None => "null".to_string(),
    };
    let mut out = String::with_capacity(LOADER_MJS.len() + 2048);
    out.push_str("#!/usr/bin/env node\n");
    out.push_str("// Generated by `baml build --wasm`.\n\n");
    out.push_str(LOADER_MJS);
    out.push_str("\nconst BAML_PROG_NAME = ");
    out.push_str(&prog_json);
    out.push_str(";\nconst BAML_SUPPORTS_RUNTIME_COMPILE = ");
    out.push_str(if supports_runtime_compile {
        "true"
    } else {
        "false"
    });
    out.push_str(";\nconst BAML_WASM_FILENAME = ");
    out.push_str(&wasm_file_json);
    out.push_str(";\nconst BAML_WASM_COMPILER_FILENAME = ");
    out.push_str(&compiler_file_json);
    out.push_str(
        r#";

/**
 * Loads and instantiates the packaged BAML WebAssembly module (Cloudflare
 * Workers, browsers, and Node). Pass `{ module: wasmModule }` with a statically
 * imported `WebAssembly.Module` in Cloudflare Workers (`workerd`).
 */
export async function instantiate(options = {}) {
  let resolvedOptions = options;
  if (
    options.compiler === undefined &&
    options.module === undefined &&
    BAML_WASM_COMPILER_FILENAME !== null
  ) {
    const compilerUrl = new URL(
      "./" + encodeURIComponent(BAML_WASM_COMPILER_FILENAME),
      import.meta.url,
    );
    if (
      typeof process !== "undefined" &&
      process.versions?.node !== undefined &&
      compilerUrl.protocol === "file:"
    ) {
      const nodeImport = (spec) => import(/* @vite-ignore */ spec);
      const fs = await nodeImport("node:" + "fs/promises");
      resolvedOptions = { ...options, compiler: await fs.readFile(compilerUrl) };
    } else if (typeof fetch === "function") {
      const resp = await fetch(compilerUrl);
      if (resp.ok) {
        resolvedOptions = { ...options, compiler: resp };
      }
    }
  }
  if (resolvedOptions.module !== undefined) {
    return BamlRuntime.instantiate(resolvedOptions.module, resolvedOptions);
  }
  const url = new URL("./" + encodeURIComponent(BAML_WASM_FILENAME), import.meta.url);
  if (typeof process !== "undefined" && process.versions?.node !== undefined && url.protocol === "file:") {
    const nodeImport = (spec) => import(/* @vite-ignore */ spec);
    const fs = await nodeImport("node:" + "fs/promises");
    const bytes = await fs.readFile(url);
    return BamlRuntime.instantiate(bytes, resolvedOptions);
  }
  return BamlRuntime.instantiate(fetch(url), resolvedOptions);
}

"#,
    );
    append_node_cli_footer(&mut out);
    out
}

/// Safely renders the single-file `--wasm-embed` `.mjs` containing gzip-compressed
/// wasm decoded via `DecompressionStream("gzip")` (and fast `Buffer.from` on Node 22).
fn render_embedded_mjs(
    prog_name: &str,
    wasm_gzip_b64: &str,
    supports_runtime_compile: bool,
) -> String {
    let prog_json = serde_json::to_string(prog_name).expect("string serializes to JSON");
    let mut out = String::with_capacity(LOADER_MJS.len() + wasm_gzip_b64.len() + 2560);
    out.push_str("#!/usr/bin/env node\n");
    out.push_str("// Generated by `baml build --wasm --wasm-embed`.\n\n");
    out.push_str(LOADER_MJS);
    out.push_str("\nconst BAML_PROG_NAME = ");
    out.push_str(&prog_json);
    out.push_str(";\nconst BAML_SUPPORTS_RUNTIME_COMPILE = ");
    out.push_str(if supports_runtime_compile {
        "true"
    } else {
        "false"
    });
    out.push_str(";\nconst BAML_WASM_GZIP_B64 = \"");
    out.push_str(wasm_gzip_b64);
    out.push_str(
        r#""

async function decodeEmbeddedWasm() {
  let gz;
  if (typeof Buffer !== "undefined") {
    const buf = Buffer.from(BAML_WASM_GZIP_B64, "base64");
    gz = new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
  } else {
    const bin = atob(BAML_WASM_GZIP_B64);
    gz = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) gz[i] = bin.charCodeAt(i);
  }
  const ds = new DecompressionStream("gzip");
  const writer = ds.writable.getWriter();
  writer.write(gz);
  writer.close();
  const chunks = [];
  const reader = ds.readable.getReader();
  let total = 0;
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    chunks.push(value);
    total += value.length;
  }
  const out = new Uint8Array(total);
  let off = 0;
  for (const c of chunks) {
    out.set(c, off);
    off += c.length;
  }
  return out;
}

/** Loads and instantiates the embedded BAML WebAssembly module (browser + Node). */
export async function instantiate(options = {}) {
  if (options.module !== undefined) {
    return BamlRuntime.instantiate(options.module, options);
  }
  const bytes = await decodeEmbeddedWasm();
  return BamlRuntime.instantiate(bytes, options);
}

"#,
    );
    append_node_cli_footer(&mut out);
    out
}

/// Appends the guarded Node-only CLI entrypoint (zero top-level `node:*` imports,
/// so browsers and bundlers tree-shake or ignore it cleanly).
fn append_node_cli_footer(out: &mut String) {
    out.push_str(
        r#"// Guarded Node CLI entrypoint: zero top-level `await` and zero statically
// analyzable `node:*` imports so Cloudflare Workers (`workerd`), Wrangler,
// browsers, and bundlers evaluate this module cleanly without `nodejs_compat`.
if (typeof process !== "undefined" && process.versions?.node !== undefined && process.argv?.[1]) {
  void (async () => {
    const nodeImport = (spec) => import(/* @vite-ignore */ spec);
    const { pathToFileURL } = await nodeImport("node:" + "url");
    const { realpathSync } = await nodeImport("node:" + "fs");
    let isMain = false;
    try {
      isMain = import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href;
    } catch {
      isMain = import.meta.url === pathToFileURL(process.argv[1]).href;
    }
    if (!isMain) return;
    const fs = await nodeImport("node:" + "fs/promises");
    const fsSync = await nodeImport("node:" + "fs");
    const os = await nodeImport("node:" + "os");
    const path = await nodeImport("node:" + "path");
    const crypto = await nodeImport("node:" + "crypto");
    const enc = new TextEncoder();
    const mapErrno = (err) => {
      switch (err?.code) {
        case "ENOENT": return FsErr.NOT_FOUND;
        case "EACCES": case "EPERM": return FsErr.PERMISSION_DENIED;
        case "EEXIST": return FsErr.ALREADY_EXISTS;
        case "EISDIR": return FsErr.IS_A_DIRECTORY;
        case "ENOTDIR": return FsErr.NOT_A_DIRECTORY;
        case "EINVAL": return FsErr.INVALID_PATH;
        default: return FsErr.OTHER;
      }
    };
    const handles = new Map();
    const appendQueues = new Map();
    let nextHandle = 1;
    const serializeAppend = (inodeKey, fn) => {
      const prev = appendQueues.get(inodeKey) ?? Promise.resolve();
      const next = prev.then(fn);
      const tail = next.catch(() => {});
      appendQueues.set(inodeKey, tail);
      tail.finally(() => { if (appendQueues.get(inodeKey) === tail) appendQueues.delete(inodeKey); });
      return next;
    };
    const nodeFs = {
      async exec(kind, req) {
        const v = new DataView(req.buffer, req.byteOffset, req.byteLength);
        try {
          switch (kind) {
            case FsOp.CWD: return enc.encode(process.cwd());
            case FsOp.EXISTS: { const [p] = fsCodec.readStr(req, 0); try { await fs.access(p); return new Uint8Array([1]); } catch { return new Uint8Array([0]); } }
            case FsOp.READ_FILE: { const [p] = fsCodec.readStr(req, 0); const b = await fs.readFile(p); return new Uint8Array(b.buffer, b.byteOffset, b.byteLength); }
            case FsOp.WRITE_FILE: { const [p, o] = fsCodec.readStr(req, 0); const [d] = fsCodec.readBytes(req, o); await fs.writeFile(p, d); return new Uint8Array(0); }
            case FsOp.WRITE_ATOMIC: {
              const [p, o] = fsCodec.readStr(req, 0); const [d] = fsCodec.readBytes(req, o);
              const tmp = path.join(path.dirname(p), `.baml-tmp-${process.pid}-${crypto.randomBytes(6).toString("hex")}`);
              try { await fs.writeFile(tmp, d); await fs.rename(tmp, p); } catch (e) { await fs.unlink(tmp).catch(() => {}); throw e; }
              return new Uint8Array(0);
            }
            case FsOp.STAT: {
              const [p, o] = fsCodec.readStr(req, 0);
              const st = req[o] !== 0 ? await fs.stat(p) : await fs.lstat(p);
              const k = st.isFile() ? FsKind.FILE : st.isDirectory() ? FsKind.DIR : st.isSymbolicLink() ? FsKind.SYMLINK : FsKind.OTHER;
              return fsCodec.encodeStat(k, st.size, (st.mode & 0o111) !== 0, st.mtimeMs);
            }
            case FsOp.READ_DIR: {
              const [p] = fsCodec.readStr(req, 0);
              const ds = await fs.readdir(p, { withFileTypes: true });
              const es = ds.map((d) => ({ name: d.name, kind: d.isFile() ? FsKind.FILE : d.isDirectory() ? FsKind.DIR : d.isSymbolicLink() ? FsKind.SYMLINK : FsKind.OTHER }));
              es.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
              return fsCodec.encodeReadDir(es);
            }
            case FsOp.MKDIR: { const [p, o] = fsCodec.readStr(req, 0); await fs.mkdir(p, { recursive: req[o] !== 0 }); return new Uint8Array(0); }
            case FsOp.REMOVE: { const [p, o] = fsCodec.readStr(req, 0); const m = req[o] ?? 0; if (m === 0) await fs.unlink(p); else if (m === 1) await fs.rmdir(p); else { const st = await fs.lstat(p); if (!st.isDirectory()) throw { code: FsErr.OTHER, message: `${p}: not a directory` }; await fs.rm(p, { recursive: true, force: false }); } return new Uint8Array(0); }
            case FsOp.RENAME: { const [s, o] = fsCodec.readStr(req, 0); const [d] = fsCodec.readStr(req, o); await fs.rename(s, d); return new Uint8Array(0); }
            case FsOp.COPY: { const [s, o] = fsCodec.readStr(req, 0); const [d] = fsCodec.readStr(req, o); await fs.copyFile(s, d); return new Uint8Array(0); }
            case FsOp.CANONICALIZE: { const [p] = fsCodec.readStr(req, 0); return enc.encode(await fs.realpath(p)); }
            case FsOp.MAKE_TEMP_DIR: { const [pre] = fsCodec.readStr(req, 0); const tb = os.tmpdir(); const base = tb.endsWith(path.sep) ? tb : tb + path.sep; return enc.encode(await fs.mkdtemp(base + pre)); }
            case FsOp.CHMOD: { const [p, o] = fsCodec.readStr(req, 0); await fs.chmod(p, v.getUint32(o, true)); return new Uint8Array(0); }
            case FsOp.SYMLINK: { const [t, o] = fsCodec.readStr(req, 0); const [l] = fsCodec.readStr(req, o); await fs.symlink(t, l); return new Uint8Array(0); }
            case FsOp.OPEN: {
              const [p, o] = fsCodec.readStr(req, 0); const fl = v.getUint32(o, true);
              const rd = (fl & 1) !== 0, wr = (fl & 2) !== 0, cr = (fl & 4) !== 0, tr = (fl & 8) !== 0, ap = (fl & 16) !== 0, cn = (fl & 32) !== 0;
              let fh;
              if (cn) {
                const fc = fsSync.constants;
                fh = await fs.open(p, (rd ? fc.O_RDWR : fc.O_WRONLY) | fc.O_CREAT | fc.O_EXCL | (fc.O_NOFOLLOW ?? 0), 0o666);
              } else {
                const m = ap ? (rd ? "a+" : "a") : (wr && tr) ? (rd ? "w+" : "w") : (rd && wr) ? (cr ? "w+" : "r+") : wr ? (cr ? "w" : "r+") : "r";
                fh = await fs.open(p, m);
              }
              const h = nextHandle++;
              let inodeKey = null;
              if (ap) {
                let st;
                try { st = await fh.stat(); } catch (e) { await fh.close().catch(() => {}); throw e; }
                if (st.isFile()) inodeKey = `${st.dev}:${st.ino}`;
              }
              handles.set(h, { fh, pos: 0, append: ap, inodeKey, kind: "file", closed: false, chain: Promise.resolve() });
              return fsCodec.encodeU32(h);
            }
            case FsOp.FILE_READ: {
              const h = v.getUint32(0, true), cap = v.getUint32(4, true), rec = handles.get(h);
              if (!rec || rec.kind !== "file") throw { code: FsErr.OTHER, message: "File handle is closed" };
              const next = rec.chain.then(async () => {
                if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
                if (rec.pos === null) throw { code: FsErr.OTHER, message: "file cursor position is unknown after append" };
                const want = cap === 0 ? Math.max(0, (await rec.fh.stat()).size - rec.pos) : cap;
                if (want === 0) return new Uint8Array(0);
                const buf = Buffer.allocUnsafe(want);
                const { bytesRead } = await rec.fh.read(buf, 0, want, rec.pos);
                rec.pos += bytesRead;
                return new Uint8Array(buf.buffer, buf.byteOffset, bytesRead);
              });
              rec.chain = next.catch(() => {});
              return await next;
            }
            case FsOp.FILE_WRITE: {
              const h = v.getUint32(0, true), [chunk] = fsCodec.readBytes(req, 4), rec = handles.get(h);
              if (!rec || rec.kind !== "file") throw { code: FsErr.OTHER, message: "File handle is closed" };
              const next = rec.chain.then(async () => {
                if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
                let bytesWritten;
                if (rec.append) {
                  if (rec.inodeKey !== null) {
                    bytesWritten = await serializeAppend(rec.inodeKey, async () => {
                      const { bytesWritten: bw } = await rec.fh.write(chunk, 0, chunk.length, null);
                      try { rec.pos = (await rec.fh.stat()).size; } catch { rec.pos = null; }
                      return bw;
                    });
                  } else {
                    ({ bytesWritten } = await rec.fh.write(chunk, 0, chunk.length, null));
                    try { const st = await rec.fh.stat(); rec.pos = st.isCharacterDevice() ? st.size : null; } catch { rec.pos = null; }
                  }
                } else {
                  if (rec.pos === null) throw { code: FsErr.OTHER, message: "file cursor position is unknown" };
                  ({ bytesWritten } = await rec.fh.write(chunk, 0, chunk.length, rec.pos));
                  rec.pos += bytesWritten;
                }
                return fsCodec.encodeU64(bytesWritten);
              });
              rec.chain = next.catch(() => {});
              return await next;
            }
            case FsOp.FILE_SEEK: {
              const h = v.getUint32(0, true), w = req[4], d = v.getBigInt64(5, true), rec = handles.get(h);
              if (!rec || rec.kind !== "file") throw { code: FsErr.OTHER, message: "File handle is closed" };
              const next = rec.chain.then(async () => {
                if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
                if (w === 1 && rec.pos === null) throw { code: FsErr.OTHER, message: "file cursor position is unknown after append" };
                const base = w === 0 ? 0n : w === 1 ? BigInt(rec.pos) : BigInt((await rec.fh.stat()).size);
                const target = base + d;
                if (target < 0n) throw { code: FsErr.INVALID_PATH, message: "seek before start of file" };
                if (target > BigInt(Number.MAX_SAFE_INTEGER)) throw { code: FsErr.OTHER, message: "seek offset exceeds exact JavaScript integer range" };
                rec.pos = Number(target);
                return fsCodec.encodeU64(target);
              });
              rec.chain = next.catch(() => {});
              return await next;
            }
            case FsOp.FILE_FLUSH: {
              const rec = handles.get(v.getUint32(0, true));
              if (!rec || rec.kind !== "file") throw { code: FsErr.OTHER, message: "File handle is closed" };
              const next = rec.chain.then(async () => {
                if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
                await rec.fh.sync();
                return new Uint8Array(0);
              });
              rec.chain = next.catch(() => {});
              return await next;
            }
            case FsOp.FILE_TRUNCATE: {
              const rec = handles.get(v.getUint32(0, true)), len = v.getBigUint64(4, true);
              if (!rec || rec.kind !== "file") throw { code: FsErr.OTHER, message: "File handle is closed" };
              if (len > BigInt(Number.MAX_SAFE_INTEGER)) throw { code: FsErr.OTHER, message: "length exceeds exact JavaScript integer range" };
              const next = rec.chain.then(async () => {
                if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
                await rec.fh.truncate(Number(len));
                return new Uint8Array(0);
              });
              rec.chain = next.catch(() => {});
              return await next;
            }
            case FsOp.FILE_CLOSE: {
              const h = v.getUint32(0, true), rec = handles.get(h);
              if (!rec || rec.kind !== "file") return new Uint8Array(0);
              handles.delete(h);
              const next = rec.chain.then(async () => {
                if (rec.closed) return new Uint8Array(0);
                rec.closed = true;
                await rec.fh.close();
                return new Uint8Array(0);
              });
              rec.chain = next.catch(() => {});
              return await next;
            }
            case FsOp.LOCK: throw { code: FsErr.UNSUPPORTED, message: "baml.fs.lock requires OS advisory file locks, which Node's node:fs does not expose" };
            default: throw { code: FsErr.UNSUPPORTED, message: `unsupported fs op ${kind}` };
          }
        } catch (e) {
          if (typeof e?.code === "number") throw e;
          throw { code: mapErrno(e), message: e?.message ?? String(e) };
        }
      },
      closeHandle(h) {
        const rec = handles.get(h >>> 0);
        if (!rec) return;
        handles.delete(h >>> 0);
        rec.closed = true;
        (rec.chain ?? Promise.resolve()).finally(() => rec.fh.close().catch(() => {}));
      },
    };
    const argv = process.argv.slice(2);
    const compiler =
      BAML_SUPPORTS_RUNTIME_COMPILE && process.env.BAML_WASM_COMPILER
        ? await fs.readFile(process.env.BAML_WASM_COMPILER)
        : undefined;
    const rt = await instantiate({
      env: process.env,
      args: [BAML_PROG_NAME, ...argv],
      fs: nodeFs,
      compiler,
      gcStress: process.env.BAML_GC_STRESS === "1",
    });
    try {
      const outcome = await rt.callRaw(BAML_PROG_NAME, argv, { packed: true });
      if (outcome.status === "returned") {
        if (outcome.display !== null && outcome.display !== undefined) {
          process.stdout.write(outcome.display);
          if (!outcome.display.endsWith("\n")) process.stdout.write("\n");
        }
        process.exitCode = 0;
      } else {
        if (outcome.kind !== "exit") {
          if (outcome.message) {
            process.stderr.write(outcome.message);
            if (!outcome.message.endsWith("\n")) process.stderr.write("\n");
          }
          if (outcome.context) {
            process.stderr.write(outcome.context);
            if (!outcome.context.endsWith("\n")) process.stderr.write("\n");
          }
        }
        process.exitCode = outcome.exit_code ?? 1;
      }
    } finally {
      rt.close();
    }
  })().catch((err) => {
    process.stderr.write(`${err?.stack ?? err}\n`);
    process.exitCode = 1;
  });
}
"#,
    );
}

/// Matches the planner's structural `ToJson` interface decision
/// (`baml_native_plan/src/reach.rs`), rejecting unrelated user-defined
/// interfaces that merely happen to be named `ToJson`.
fn is_structural_to_json_interface(
    linked: &LinkedMirProgram,
    iface_id: baml_bcu::TypeDefId,
) -> bool {
    let (pkg_idx, td) = linked.type_def(iface_id);
    let baml_bcu::LocalTypeDecl::Interface(decl) = &td.decl else {
        return false;
    };
    if let Some((kind, _)) = &decl.structural_default {
        return *kind == StructuralInterface::ToJson;
    }
    matches!(
        linked.package(*pkg_idx).kind,
        PackageKind::Language(lang) if lang.manifest_name() == "baml"
    ) && td.name.as_str() == "ToJson"
}

fn class_has_custom_to_json(linked: &LinkedMirProgram, cid: baml_bcu::TypeDefId) -> bool {
    linked.impl_rules.iter().any(|(_, rule)| {
        matches!(
            &rule.for_ty_pattern,
            TyTemplate::Class(target, _) if *target == cid
        ) && is_structural_to_json_interface(linked, rule.interface)
            && StructuralInterface::ToJson
                .native_methods()
                .iter()
                .any(|&(method_name, _)| {
                    rule.methods.iter().any(|(n, fid)| {
                        n.as_str() == method_name
                            && !linked.func(*fid).1.body.origin.is_auto_derived()
                    })
                })
    })
}

/// Canonical instantiated type key used for preflight `uint8array` reachability
/// checking so generic instantiations like `Box<Box<uint8array>>` remain
/// distinct while completed checks are memoized in O(N) time.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ResolvedCheckTy {
    Uint8Array,
    List(Box<Self>),
    Map(Box<Self>, Box<Self>),
    Tuple(Vec<Self>),
    Union(Vec<Self>),
    Class(baml_bcu::TypeDefId, Vec<Self>),
    TypeAlias(baml_bcu::TypeDefId),
    Other,
}

impl ResolvedCheckTy {
    fn node_count(&self) -> usize {
        match self {
            Self::Uint8Array | Self::Other | Self::TypeAlias(_) => 1,
            Self::List(inner) => 1 + inner.node_count(),
            Self::Map(k, v) => 1 + k.node_count() + v.node_count(),
            Self::Tuple(es) | Self::Union(es) | Self::Class(_, es) => {
                1 + es.iter().map(Self::node_count).sum::<usize>()
            }
        }
    }
}

fn spend_budget(budget: &mut usize, cost: usize) -> Option<()> {
    *budget = budget.checked_sub(cost)?;
    Some(())
}

fn resolve_realized_ty(ty: &RealizedTy, budget: &mut usize) -> Option<ResolvedCheckTy> {
    spend_budget(budget, 1)?;
    Some(match ty {
        RealizedTy::Uint8Array => ResolvedCheckTy::Uint8Array,
        RealizedTy::List(inner) => {
            ResolvedCheckTy::List(Box::new(resolve_realized_ty(inner, budget)?))
        }
        RealizedTy::Map { key, value } => ResolvedCheckTy::Map(
            Box::new(resolve_realized_ty(key, budget)?),
            Box::new(resolve_realized_ty(value, budget)?),
        ),
        RealizedTy::Tuple(elems) => ResolvedCheckTy::Tuple(
            elems
                .iter()
                .map(|e| resolve_realized_ty(e, budget))
                .collect::<Option<Vec<_>>>()?,
        ),
        RealizedTy::Union(elems) => ResolvedCheckTy::Union(
            elems
                .iter()
                .map(|e| resolve_realized_ty(e, budget))
                .collect::<Option<Vec<_>>>()?,
        ),
        RealizedTy::Class(cid, args) => ResolvedCheckTy::Class(
            *cid,
            args.iter()
                .map(|a| resolve_realized_ty(a, budget))
                .collect::<Option<Vec<_>>>()?,
        ),
        RealizedTy::TypeAlias(aid) => ResolvedCheckTy::TypeAlias(*aid),
        _ => ResolvedCheckTy::Other,
    })
}

fn resolve_ty_template(
    ty: &TyTemplate,
    type_args: &[ResolvedCheckTy],
    budget: &mut usize,
) -> Option<ResolvedCheckTy> {
    if let TyTemplate::TypeArgRef(idx) = ty {
        return match type_args.get(*idx as usize) {
            Some(arg) => {
                spend_budget(budget, arg.node_count())?;
                Some(arg.clone())
            }
            None => {
                spend_budget(budget, 1)?;
                Some(ResolvedCheckTy::Other)
            }
        };
    }
    spend_budget(budget, 1)?;
    Some(match ty {
        TyTemplate::Uint8Array => ResolvedCheckTy::Uint8Array,
        TyTemplate::List(inner) => {
            ResolvedCheckTy::List(Box::new(resolve_ty_template(inner, type_args, budget)?))
        }
        TyTemplate::Map { key, value } => ResolvedCheckTy::Map(
            Box::new(resolve_ty_template(key, type_args, budget)?),
            Box::new(resolve_ty_template(value, type_args, budget)?),
        ),
        TyTemplate::Tuple(elems) => ResolvedCheckTy::Tuple(
            elems
                .iter()
                .map(|e| resolve_ty_template(e, type_args, budget))
                .collect::<Option<Vec<_>>>()?,
        ),
        TyTemplate::Union(elems) => ResolvedCheckTy::Union(
            elems
                .iter()
                .map(|e| resolve_ty_template(e, type_args, budget))
                .collect::<Option<Vec<_>>>()?,
        ),
        TyTemplate::Class(cid, args) => ResolvedCheckTy::Class(
            *cid,
            args.iter()
                .map(|a| resolve_ty_template(a, type_args, budget))
                .collect::<Option<Vec<_>>>()?,
        ),
        TyTemplate::TypeAlias(aid) => ResolvedCheckTy::TypeAlias(*aid),
        _ => ResolvedCheckTy::Other,
    })
}

enum Uint8ArrayScan {
    Clean,
    FoundBytes,
    GraphTooComplex,
}

/// Iteratively checks whether `root` can reach an unencoded `uint8array` field
/// in bounded work (`MAX_TYPE_NODES` total resolved type nodes) and O(V + E)
/// nominal visits per export, visiting each distinct resolved instantiation at
/// most once even across cyclic diamond graphs. Non-regular generic expansions
/// (such as `Grow<Pair<T, T>>`) hit the node budget before allocating oversized
/// keys and return `GraphTooComplex` instead of silently treating an incomplete
/// scan as clean.
fn scan_unencoded_uint8array(linked: &LinkedMirProgram, root: &TyTemplate) -> Uint8ArrayScan {
    const MAX_VISITED_TYPES: usize = 4096;
    const MAX_TYPE_NODES: usize = 16_384;

    let mut budget = MAX_TYPE_NODES;
    let Some(root_ty) = resolve_ty_template(root, &[], &mut budget) else {
        return Uint8ArrayScan::GraphTooComplex;
    };

    let mut visited: std::collections::HashSet<ResolvedCheckTy> = std::collections::HashSet::new();
    let mut queue: std::collections::VecDeque<ResolvedCheckTy> =
        std::collections::VecDeque::from([root_ty]);

    while let Some(ty) = queue.pop_front() {
        match ty {
            ResolvedCheckTy::Uint8Array => return Uint8ArrayScan::FoundBytes,
            ResolvedCheckTy::Other => {}
            ResolvedCheckTy::List(inner) => queue.push_back(*inner),
            ResolvedCheckTy::Map(key, value) => {
                queue.push_back(*key);
                queue.push_back(*value);
            }
            ResolvedCheckTy::Tuple(elems) | ResolvedCheckTy::Union(elems) => {
                queue.extend(elems);
            }
            ResolvedCheckTy::Class(cid, ref args) => {
                if !visited.insert(ty.clone()) {
                    continue;
                }
                if visited.len() > MAX_VISITED_TYPES {
                    return Uint8ArrayScan::GraphTooComplex;
                }
                if let baml_bcu::LocalTypeDecl::Class(cls) = &linked.type_def(cid).1.decl
                    && !class_has_custom_to_json(linked, cid)
                {
                    // Visit every runtime field (including `@skip` fields, which
                    // remain in runtime metadata and are still visited by the
                    // lean JSON encoder).
                    for field in &cls.fields {
                        let Some(field_ty) =
                            resolve_ty_template(&field.template, args, &mut budget)
                        else {
                            return Uint8ArrayScan::GraphTooComplex;
                        };
                        queue.push_back(field_ty);
                    }
                }
            }
            ResolvedCheckTy::TypeAlias(aid) => {
                if !visited.insert(ty) {
                    continue;
                }
                if visited.len() > MAX_VISITED_TYPES {
                    return Uint8ArrayScan::GraphTooComplex;
                }
                if let baml_bcu::LocalTypeDecl::RecursiveTypeAlias { definition } =
                    &linked.type_def(aid).1.decl
                {
                    let Some(def_ty) = resolve_realized_ty(definition, &mut budget) else {
                        return Uint8ArrayScan::GraphTooComplex;
                    };
                    queue.push_back(def_ty);
                }
            }
        }
    }
    Uint8ArrayScan::Clean
}

/// Rejects plain exported functions whose return type (directly or via a
/// reachable serialized class field without a custom `ToJson` codec) contains
/// `uint8array`, because the JSON result codec requires explicit encoding
/// (`to_base64()` / `to_hex()`) rather than serializing raw bytes implicitly.
pub(crate) fn validate_wasm_export_signatures(
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
) -> Result<()> {
    for &fid in &roots.funcs {
        let (pkg, lf) = linked.func(fid);
        if let Some(sig) = &lf.body.signature {
            match scan_unencoded_uint8array(linked, &sig.return_type) {
                Uint8ArrayScan::Clean => {}
                Uint8ArrayScan::FoundBytes => {
                    let name = baml_wasm::format_func_display_name(linked, *pkg, &lf.key);
                    anyhow::bail!(
                        "exported function `{name}` returns `uint8array` (directly or in a \
                         serialized class field), which cannot be serialized directly to JSON by \
                         `baml build --wasm`; return an explicitly encoded `string` (for example \
                         via `to_base64()` or `to_hex()`) or implement `ToJson` instead"
                    );
                }
                Uint8ArrayScan::GraphTooComplex => {
                    let name = baml_wasm::format_func_display_name(linked, *pkg, &lf.key);
                    anyhow::bail!(
                        "exported function `{name}` has a return type graph too large to validate \
                         for unencoded `uint8array` fields in `baml build --wasm`"
                    );
                }
            }
        }
    }
    Ok(())
}

fn ts_input_type_of(ty: &TyTemplate) -> String {
    match ty {
        TyTemplate::Null => "null".to_string(),
        TyTemplate::Bool => "boolean".to_string(),
        TyTemplate::Int => "number | bigint".to_string(),
        TyTemplate::Float => "number".to_string(),
        TyTemplate::String => "string".to_string(),
        TyTemplate::Uint8Array => "never".to_string(),
        TyTemplate::Bigint => "string | number | bigint".to_string(),
        TyTemplate::List(inner) => format!("Array<{}>", ts_input_type_of(inner)),
        TyTemplate::Map { value, .. } => format!("Record<string, {}>", ts_input_type_of(value)),
        TyTemplate::Tuple(elems) => {
            let parts: Vec<String> = elems.iter().map(ts_input_type_of).collect();
            format!("[{}]", parts.join(", "))
        }
        TyTemplate::Union(members) => {
            let parts: Vec<String> = members.iter().map(ts_input_type_of).collect();
            if parts.is_empty() {
                "never".to_string()
            } else {
                parts.join(" | ")
            }
        }
        TyTemplate::Never => "never".to_string(),
        _ => "unknown".to_string(),
    }
}

fn ts_output_type_of(ty: &TyTemplate) -> String {
    match ty {
        TyTemplate::Null => "null".to_string(),
        TyTemplate::Bool => "boolean".to_string(),
        // Safe integers decode as `number`; 64-bit BAML `int` values outside
        // `±Number.MAX_SAFE_INTEGER` are preserved as exact decimal strings.
        TyTemplate::Int => "number | string".to_string(),
        TyTemplate::Float => "number".to_string(),
        TyTemplate::String => "string".to_string(),
        TyTemplate::Uint8Array => "never".to_string(),
        // Safe integers decode as `number`; integers outside `±Number.MAX_SAFE_INTEGER`
        // are preserved as exact decimal strings by `BamlRuntime.call`.
        TyTemplate::Bigint => "string | number".to_string(),
        TyTemplate::List(inner) => format!("Array<{}>", ts_output_type_of(inner)),
        TyTemplate::Map { value, .. } => format!("Record<string, {}>", ts_output_type_of(value)),
        TyTemplate::Tuple(elems) => {
            let parts: Vec<String> = elems.iter().map(ts_output_type_of).collect();
            format!("[{}]", parts.join(", "))
        }
        TyTemplate::Union(members) => {
            let parts: Vec<String> = members.iter().map(ts_output_type_of).collect();
            if parts.is_empty() {
                "never".to_string()
            } else {
                parts.join(" | ")
            }
        }
        TyTemplate::Never => "never".to_string(),
        _ => "unknown".to_string(),
    }
}

/// Emits a `.d.mts` TypeScript declaration file describing the packaged module
/// and every exported BAML function in `roots`.
pub(crate) fn generate_dts(linked: &LinkedMirProgram, roots: &CompileRoots) -> String {
    let mut out = String::from(
        r#"// Generated by `baml build --wasm`.

export interface BamlFsProvider {
  exec(kind: number, request: Uint8Array, signal?: AbortSignal): Promise<Uint8Array>;
  closeHandle?(handle: number): void;
}

export declare const FsOp: Readonly<{
  READ_FILE: 1;
  WRITE_FILE: 2;
  STAT: 3;
  READ_DIR: 4;
  MKDIR: 5;
  REMOVE: 6;
  RENAME: 7;
  COPY: 8;
  EXISTS: 9;
  CANONICALIZE: 10;
  CWD: 11;
  MAKE_TEMP_DIR: 12;
  OPEN: 13;
  FILE_READ: 14;
  FILE_WRITE: 15;
  FILE_SEEK: 16;
  FILE_FLUSH: 17;
  CHMOD: 18;
  SYMLINK: 19;
  WRITE_ATOMIC: 20;
  LOCK: 21;
  FILE_CLOSE: 22;
  FILE_TRUNCATE: 23;
}>;

export declare const FsErr: Readonly<{
  OTHER: 0;
  NOT_FOUND: 1;
  PERMISSION_DENIED: 2;
  ALREADY_EXISTS: 3;
  IS_A_DIRECTORY: 4;
  NOT_A_DIRECTORY: 5;
  INVALID_PATH: 6;
  UNSUPPORTED: 7;
}>;

export declare const FsKind: Readonly<{
  FILE: 0;
  DIR: 1;
  SYMLINK: 2;
  OTHER: 3;
}>;

export declare function encodeFsError(code: number, message: unknown): Uint8Array;

export declare const fsCodec: Readonly<{
  readStr(buf: Uint8Array, off: number): [string, number];
  readBytes(buf: Uint8Array, off: number): [Uint8Array, number];
  encodeStat(kind: number, size: number | bigint, isExec: boolean, mtimeMs?: number | null): Uint8Array;
  encodeReadDir(entries: ReadonlyArray<{ name: string; kind: number }>): Uint8Array;
  encodeU32(n: number): Uint8Array;
  encodeU64(n: number | bigint): Uint8Array;
}>;

export interface BamlInstantiateOptions {
  /** Pre-compiled `WebAssembly.Module` (required in Cloudflare Workers `workerd`) or raw bytes/Response. */
  module?: WebAssembly.Module | ArrayBuffer | Uint8Array | Response | Promise<Response>;
  env?: Record<string, string | undefined>;
  args?: string[];
  stdout?: (bytes: Uint8Array) => void;
  stderr?: (bytes: Uint8Array) => void;
  fs?: BamlFsProvider;
  maxHeapBytes?: number;
  initialHeapBytes?: number;
  taskStackSize?: number;
  timeSliceMs?: number;
  fuel?: number;
  maxTurnPolls?: number;
  maxTickPolls?: number;
  tickBudgetMs?: number;
  gcStress?: boolean;
  /** Detect when all pending BAML calls are blocked with no timers or host ops (default `true`). */
  detectDeadlocks?: boolean;
  /** Optional sidecar `compiler.wasm` module/instance/bytes/Response or binary Borsh compile callback `(request: Uint8Array) => Uint8Array` for `reflect.Package.compile`. Passing a `WebAssembly.Module`, `BufferSource`, or `Response` instantiates asynchronously during `instantiate()` and lets the loader re-instantiate a fresh sidecar after a trap. */
  compiler?: WebAssembly.Module | WebAssembly.Instance | BufferSource | Response | Promise<Response> | ((request: Uint8Array) => Uint8Array);
  fetch?: typeof globalThis.fetch;
  WebSocket?: typeof globalThis.WebSocket;
}

export interface BamlCallOutcome {
  status: "returned" | "failed";
  json?: string;
  display?: string | null;
  kind?: "uncaught" | "init" | "exit" | "arguments" | "render" | "deadlock";
  message?: string;
  context?: string | null;
  exit_code?: number;
}

export interface BamlProgramInfo {
  mode: "library" | "single" | "subcommands";
  functions: Array<{
    name: string;
    doc: string;
    has_throws: boolean;
    params: Array<{ name: string; has_default: boolean }>;
  }>;
}

export declare class BamlError extends Error {
  readonly kind: string;
  readonly context: string | null;
  readonly exitCode: number;
}

export declare class BamlOutOfMemory extends Error {
  readonly code: "BAML_OUT_OF_MEMORY";
}

export declare function createMemoryFs(
  initialFiles?: Record<string, string | Uint8Array>,
  options?: { cwd?: string },
): BamlFsProvider;

export declare class BamlRuntime {
  static instantiate(
    source: BufferSource | WebAssembly.Module | Response | Promise<Response>,
    options?: BamlInstantiateOptions,
  ): Promise<BamlRuntime>;
  programInfo(): BamlProgramInfo;
  callRaw(
    name: string,
    args?: Record<string, unknown> | unknown[] | string,
    options?: { cli?: boolean; packed?: boolean },
  ): Promise<BamlCallOutcome>;
"#,
    );

    let mut known_names: Vec<String> = Vec::with_capacity(roots.funcs.len());
    for &fid in &roots.funcs {
        let (pkg, lf) = linked.func(fid);
        let name = baml_wasm::format_func_display_name(linked, *pkg, &lf.key);
        let name_json = serde_json::to_string(&name).expect("json");
        known_names.push(name_json.clone());
        let (params_ts, has_required, ret_ts) = if let Some(sig) = &lf.body.signature {
            let last_req = sig
                .param_names
                .iter()
                .enumerate()
                .rev()
                .find(|(i, _)| !sig.param_has_default.get(*i).copied().unwrap_or(false))
                .map(|(i, _)| i);
            let has_req = last_req.is_some();
            let mut named_fields: Vec<String> = Vec::with_capacity(sig.param_names.len());
            let mut tuple_elems: Vec<String> = Vec::with_capacity(sig.param_names.len());
            for (i, pname) in sig.param_names.iter().enumerate() {
                let is_opt = sig.param_has_default.get(i).copied().unwrap_or(false);
                let opt = if is_opt { "?" } else { "" };
                let ty = sig
                    .param_types
                    .get(i)
                    .map_or_else(|| "unknown".to_string(), ts_input_type_of);
                named_fields.push(format!("{pname}{opt}: {ty}"));
                // Positional arrays cannot skip an interior defaulted argument
                // without sending `null`, so every tuple element carries its
                // concrete parameter type; trailing defaults are modeled as a
                // union of tuple arities below so explicit `undefined` is not
                // accepted as an omitted non-nullable default.
                tuple_elems.push(format!("{pname}: {ty}"));
            }
            let min_arity = last_req.map_or(0, |lr| lr + 1);
            let params = if named_fields.is_empty() {
                "Record<string, never> | []".to_string()
            } else {
                let mut tuple_variants: Vec<String> =
                    Vec::with_capacity(tuple_elems.len() - min_arity + 1);
                for arity in min_arity..=tuple_elems.len() {
                    tuple_variants.push(format!("[{}]", tuple_elems[..arity].join(", ")));
                }
                format!(
                    "{{ {} }} | {}",
                    named_fields.join("; "),
                    tuple_variants.join(" | ")
                )
            };
            (params, has_req, ts_output_type_of(&sig.return_type))
        } else {
            (
                "Record<string, unknown> | unknown[]".to_string(),
                false,
                "unknown".to_string(),
            )
        };
        let arg_opt = if has_required { "" } else { "?" };
        out.push_str(&format!(
            "  call(name: {name_json}, args{arg_opt}: {params_ts}, options?: {{ cli?: false; packed?: false }}): Promise<{ret_ts}>;\n"
        ));
    }

    out.push_str(
        r#"  call<T = unknown>(
    name: string,
    args: string[] | string,
    options: { cli: true; packed?: boolean } | { cli?: boolean; packed: true },
  ): Promise<T | null>;
"#,
    );

    if known_names.is_empty() {
        out.push_str(
            r#"  call<T = unknown>(
    name: string,
    args?: Record<string, unknown> | unknown[] | string,
    options?: { cli?: false; packed?: false },
  ): Promise<T>;
"#,
        );
    } else {
        let union = known_names.join(" | ");
        out.push_str(&format!(
            "  call<T = unknown, K extends string = string>(\n\
             \x20   name: K extends {union} ? never : K,\n\
             \x20   args?: Record<string, unknown> | unknown[] | string,\n\
             \x20   options?: {{ cli?: false; packed?: false }},\n\
             \x20 ): Promise<T>;\n"
        ));
    }

    out.push_str(
        r#"  close(): void;
}

export declare function instantiate(options?: BamlInstantiateOptions): Promise<BamlRuntime>;
"#,
    );
    out
}

/// A compiled temporary wasm module + Node runner cleaned up on drop.
pub(crate) struct TempWasmRun {
    _temp_dir: tempfile::TempDir,
    pub(crate) entry_mjs: PathBuf,
}

/// Extra runner options for `baml run --wasm` / `baml run --recipe node-wasm` /
/// `baml test --recipe node-wasm`.
#[derive(Debug, Default)]
pub(crate) struct TempWasmRunOptions {
    /// Explicit `baml.sys.argv()` passed to the guest (preserving entry token at index 1).
    pub(crate) guest_argv: Option<Vec<String>>,
    /// Emit JSON (`outcome.json`) instead of display text (`outcome.display`).
    pub(crate) output_format_json: bool,
    /// Optional MIR/codegen optimization level override (defaults to `CLI_OPT_LEVEL`).
    pub(crate) opt_level: Option<baml_bcu::mir::OptLevel>,
}

/// Compiles a temporary wasm module (`Dev` profile) plus Node runner scripts
/// for `baml run --wasm`, `baml run --recipe node-wasm`, and `baml test --recipe node-wasm`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_temp_wasm_runner(
    prefix: &str,
    prog_name: &str,
    db: &ProjectDatabase,
    package: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    pack_mode: &NativePackMode,
    native_flags: &NativeBuildFlags,
    run_opts: &TempWasmRunOptions,
    reporter: &Reporter,
) -> Result<TempWasmRun> {
    let temp_dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .context("failed to create temporary directory for wasm build")?;
    let wasm_path = temp_dir.path().join("program.wasm");
    let wasm_pack_mode = convert_pack_mode(roots, pack_mode)?;
    let mut config =
        native_flags.build_config(WASM_TARGET_TRIPLE, NativeBuildProfile::Dev, reporter);
    if let Some(opt_level) = run_opts.opt_level {
        config.opt_level = opt_level;
    }

    crate::native_build::build_wasm_linked_module(
        db,
        package,
        linked,
        roots,
        Some(&wasm_pack_mode),
        &wasm_path,
        &config,
        false,
    )?;

    fs::write(temp_dir.path().join("loader.mjs"), LOADER_MJS)?;
    fs::write(temp_dir.path().join("run-node.mjs"), RUN_NODE_MJS)?;
    let prog_json = serde_json::to_string(prog_name).expect("json");
    let guest_argv_json = match &run_opts.guest_argv {
        Some(argv) => serde_json::to_string(argv).expect("json"),
        None => "undefined".to_string(),
    };
    let output_format_json = if run_opts.output_format_json {
        "\"json\""
    } else {
        "\"text\""
    };
    let supports_runtime_compile = baml_wasm::reaches_runtime_compile(linked, roots);
    let default_compiler_json =
        if supports_runtime_compile {
            let compiler_path = crate::native_link::resolve_wasm_compiler()?;
            serde_json::to_string(compiler_path.to_str().ok_or_else(|| {
                anyhow!("non-UTF-8 wasm compiler path: {}", compiler_path.display())
            })?)
            .expect("json")
        } else {
            "undefined".to_string()
        };
    let entry_src = format!(
        "import * as fs from 'node:fs/promises';\n\
         import {{ runNodeCli }} from './run-node.mjs';\n\
         const bytes = await fs.readFile(new URL('./program.wasm', import.meta.url));\n\
         process.exitCode = await runNodeCli(bytes, {{ progName: {prog_json}, argv: process.argv.slice(2), guestArgv: {guest_argv_json}, cliMode: 'packed', outputFormat: {output_format_json}, supportsRuntimeCompile: {supports_runtime_compile}, defaultCompilerPath: {default_compiler_json} }});\n"
    );
    let entry_mjs = temp_dir.path().join("entry.mjs");
    fs::write(&entry_mjs, entry_src)?;

    Ok(TempWasmRun {
        _temp_dir: temp_dir,
        entry_mjs,
    })
}

/// Derives `(<stem>.mjs, <stem>.d.mts, <stem>.wasm)` from `output_base`,
/// stripping only a trailing `.mjs` suffix if present and preserving any
/// earlier dots in the filename (e.g. `tool.v1.mjs` -> `tool.v1.{mjs,d.mts,wasm}`).
fn derive_wasm_output_paths(output_base: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let base = if output_base.extension().is_some_and(|e| e == "mjs") {
        output_base.with_extension("")
    } else {
        output_base.to_path_buf()
    };
    let append = |suffix: &str| {
        let mut s = base.as_os_str().to_os_string();
        s.push(suffix);
        PathBuf::from(s)
    };
    (append(".mjs"), append(".d.mts"), append(".wasm"))
}

fn derive_wasm_compiler_path(output_base: &Path) -> PathBuf {
    let base = if output_base.extension().is_some_and(|e| e == "mjs") {
        output_base.with_extension("")
    } else {
        output_base.to_path_buf()
    };
    let mut s = base.as_os_str().to_os_string();
    s.push(".compiler.wasm");
    PathBuf::from(s)
}

/// Spawns `node <entry_mjs> [child_args...]` with inherited stdio.
pub(crate) fn spawn_node_inherited(
    entry_mjs: &Path,
    child_args: &[String],
) -> Result<std::process::ExitStatus> {
    Command::new("node")
        .arg(entry_mjs)
        .args(child_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| {
            format!(
                "failed to execute `node {}` (ensure Node.js 22+ is installed on PATH)",
                entry_mjs.display()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_wasm_output_paths_preserves_dotted_stems() {
        let (mjs, dts, wasm) = derive_wasm_output_paths(Path::new("tool.v1.mjs"));
        assert_eq!(mjs, PathBuf::from("tool.v1.mjs"));
        assert_eq!(dts, PathBuf::from("tool.v1.d.mts"));
        assert_eq!(wasm, PathBuf::from("tool.v1.wasm"));

        let (mjs, dts, wasm) = derive_wasm_output_paths(Path::new("dir.v1/tool.v1"));
        assert_eq!(mjs, PathBuf::from("dir.v1/tool.v1.mjs"));
        assert_eq!(dts, PathBuf::from("dir.v1/tool.v1.d.mts"));
        assert_eq!(wasm, PathBuf::from("dir.v1/tool.v1.wasm"));

        let (mjs, dts, wasm) = derive_wasm_output_paths(Path::new("tool.mjs"));
        assert_eq!(mjs, PathBuf::from("tool.mjs"));
        assert_eq!(dts, PathBuf::from("tool.d.mts"));
        assert_eq!(wasm, PathBuf::from("tool.wasm"));
    }

    #[test]
    fn publish_staged_files_rolls_back_first_artifact_on_later_failure() {
        let dir = tempfile::tempdir().unwrap();
        let first_dst = dir.path().join("app.mjs");
        let second_dst = dir.path().join("app.wasm");
        fs::write(&first_dst, b"OLD_MJS").unwrap();
        fs::write(&second_dst, b"OLD_WASM").unwrap();

        let staged_first = stage_temp_file(dir.path(), b"NEW_MJS", false).unwrap();
        let staged_second = stage_temp_file(dir.path(), b"NEW_WASM", false).unwrap();
        // Remove the second staged file on disk so persisting it fails AFTER
        // the first replacement has already been published.
        fs::remove_file(&staged_second).unwrap();

        let err = publish_staged_files(
            dir.path(),
            vec![
                (first_dst.clone(), staged_first),
                (second_dst.clone(), staged_second),
            ],
        )
        .expect_err("expected publish to fail when second staged file is missing");
        assert!(
            err.to_string().contains("failed to persist"),
            "unexpected error: {err:#}"
        );
        assert_eq!(fs::read(&first_dst).unwrap(), b"OLD_MJS");
        assert_eq!(fs::read(&second_dst).unwrap(), b"OLD_WASM");
    }
}
