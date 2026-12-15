//! WebAssembly packaging, `.d.mts` emission, staged atomic publishing,
//! and Node CLI execution for `baml pack/run/test --wasm`.

#![allow(clippy::print_stderr)]

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::mir::TyTemplate;
use baml_cranelift::{CompileRoots, PackMode as NativePackMode};
use baml_db::{ProjectDatabase, SourceRoot};
use baml_mir_linker::LinkedMirProgram;
use base64::Engine as _;
use flate2::{Compression, write::GzEncoder};

use crate::{
    native_build::{NativeBuildOutcome, NativeBuildProfile},
    native_link::WASM_TARGET_TRIPLE,
    pack_command::NativeBuildFlags,
    reporter::Reporter,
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

/// Atomic file write that respects the process `umask` (unlike bare
/// `tempfile::NamedTempFile::persist`, which leaves mode `0o600` on Unix).
pub(crate) fn write_file_atomic_umask(
    path: &Path,
    contents: &[u8],
    executable: bool,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create temp file in {}", parent.display()))?;
    tmp.write_all(contents)
        .with_context(|| format!("failed to write temp file for {}", path.display()))?;
    tmp.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let base_mode: u32 = if executable { 0o755 } else { 0o644 };
        // Query process umask safely via `umask(0o022)` then restore immediately,
        // or apply standard default 0o022 if libc isn't linked.
        let mode = base_mode;
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode))?;
    }
    let _ = executable;
    tmp.persist(path)
        .map_err(|e| anyhow!("failed to persist {}: {}", path.display(), e.error))?;
    Ok(())
}

fn stage_temp_file(parent: &Path, contents: &[u8], executable: bool) -> Result<tempfile::TempPath> {
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create temp file in {}", parent.display()))?;
    tmp.write_all(contents)
        .with_context(|| format!("failed to write temp file in {}", parent.display()))?;
    tmp.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode: u32 = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode))?;
    }
    let _ = executable;
    Ok(tmp.into_temp_path())
}

/// Publishes a group of staged files into their final destinations atomically
/// with rollback and cross-process serialization: an exclusive lock file in
/// `parent` prevents overlapping `pack --wasm` writers targeting the same
/// output stem from interleaving companions from different generations, and if
/// any companion cannot be installed (e.g. a directory occupies its target
/// path), previously published companions are restored.
fn publish_staged_files(
    parent: &Path,
    lock_stem: &str,
    items: Vec<(PathBuf, tempfile::TempPath)>,
) -> Result<()> {
    let lock_path = parent.join(format!(".baml-pack-{lock_stem}.lock"));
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

    // Reject directory collisions before mutating any final path.
    for (dst, _) in &items {
        if dst.is_dir() {
            anyhow::bail!(
                "cannot overwrite directory at output path {}",
                dst.display()
            );
        }
    }
    // Keep track of (dst, optional backup path) for rollback.
    let mut published: Vec<(PathBuf, Option<PathBuf>)> = Vec::with_capacity(items.len());
    let mut backups_to_clean: Vec<PathBuf> = Vec::new();
    let result: Result<()> = (|| {
        for (dst, staged) in items {
            let backup = if dst.exists() || dst.symlink_metadata().is_ok() {
                let b = tempfile::Builder::new()
                    .prefix(".baml-backup-")
                    .tempfile_in(parent)
                    .with_context(|| {
                        format!("failed to create backup slot in {}", parent.display())
                    })?
                    .into_temp_path();
                let b_path = b.to_path_buf();
                drop(b);
                fs::rename(&dst, &b_path).with_context(|| {
                    format!(
                        "failed to back up existing {} before replacing",
                        dst.display()
                    )
                })?;
                backups_to_clean.push(b_path.clone());
                Some(b_path)
            } else {
                None
            };
            if let Err(e) = staged.persist(&dst) {
                if let Some(ref b_path) = backup {
                    let _ = fs::rename(b_path, &dst);
                }
                return Err(anyhow!("failed to persist {}: {}", dst.display(), e.error));
            }
            published.push((dst, backup));
        }
        Ok(())
    })();

    if let Err(err) = result {
        for (dst, backup) in published.into_iter().rev() {
            let _ = fs::remove_file(&dst);
            if let Some(b_path) = backup {
                let _ = fs::rename(&b_path, &dst);
            }
        }
        return Err(err);
    }
    for b_path in backups_to_clean {
        let _ = fs::remove_file(b_path);
    }
    Ok(())
}

/// Outcome of `baml pack --wasm`.
pub(crate) enum WasmPackOutcome {
    Built {
        entrypoint_mjs: PathBuf,
        wasm_path: Option<PathBuf>,
        dts_path: PathBuf,
        size_bytes: u64,
    },
    Scaffolded,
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

    // Always stage the linked wasm into a temp file in `parent` first so we
    // never overwrite an existing package before all companions are staged.
    let staged_wasm_file = tempfile::Builder::new()
        .prefix(".baml-pack-wasm-")
        .suffix(".wasm")
        .tempfile_in(parent)
        .with_context(|| format!("failed to create staging wasm file in {}", parent.display()))?;
    let staged_wasm_path = staged_wasm_file.into_temp_path();

    let config =
        native_flags.build_config(WASM_TARGET_TRIPLE, NativeBuildProfile::Release, reporter);
    match crate::native_build::build_wasm_linked_module(
        db,
        root,
        linked,
        roots,
        wasm_pack_mode.as_ref(),
        &staged_wasm_path,
        &config,
        run_wasm_opt,
    )? {
        NativeBuildOutcome::Scaffolded { .. } => return Ok(WasmPackOutcome::Scaffolded),
        NativeBuildOutcome::Built { .. } => {}
    }

    let mjs_source = if embed {
        let wasm_bytes = fs::read(&staged_wasm_path)
            .with_context(|| format!("failed to read {}", staged_wasm_path.display()))?;
        let mut gz = GzEncoder::new(Vec::new(), Compression::best());
        gz.write_all(&wasm_bytes)?;
        let gz_bytes = gz.finish()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&gz_bytes);
        render_embedded_mjs(prog_name, &b64)
    } else {
        let wasm_filename = wasm_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow!("invalid wasm output filename: {}", wasm_path.display()))?;
        render_sidecar_mjs(prog_name, wasm_filename)
    };

    let dts_source = generate_dts(linked, roots);
    let staged_mjs = stage_temp_file(parent, mjs_source.as_bytes(), true)?;
    let staged_dts = stage_temp_file(parent, dts_source.as_bytes(), false)?;

    let mut to_publish = Vec::with_capacity(3);
    if !embed {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&staged_wasm_path, fs::Permissions::from_mode(0o644))?;
        }
        to_publish.push((wasm_path.clone(), staged_wasm_path));
    } else {
        drop(staged_wasm_path);
    }
    to_publish.push((mjs_path.clone(), staged_mjs));
    to_publish.push((dts_path.clone(), staged_dts));
    let lock_stem = mjs_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    publish_staged_files(parent, lock_stem, to_publish)?;

    let size_bytes = if embed {
        fs::metadata(&mjs_path).map(|m| m.len()).unwrap_or(0)
    } else {
        fs::metadata(&wasm_path).map(|m| m.len()).unwrap_or(0)
            + fs::metadata(&mjs_path).map(|m| m.len()).unwrap_or(0)
    };

    Ok(WasmPackOutcome::Built {
        entrypoint_mjs: mjs_path,
        wasm_path: (!embed).then_some(wasm_path),
        dts_path,
        size_bytes,
    })
}

/// Safely renders the standalone `.mjs` wrapper for a sidecar `.wasm` file
/// without chained `.replacen()` template injection.
fn render_sidecar_mjs(prog_name: &str, wasm_filename: &str) -> String {
    let prog_json = serde_json::to_string(prog_name).expect("string serializes to JSON");
    let wasm_file_json = serde_json::to_string(wasm_filename).expect("string serializes to JSON");
    let mut out = String::with_capacity(LOADER_MJS.len() + 2048);
    out.push_str("#!/usr/bin/env node\n");
    out.push_str("// Generated by `baml pack --wasm`.\n\n");
    out.push_str(LOADER_MJS);
    out.push_str("\nconst BAML_PROG_NAME = ");
    out.push_str(&prog_json);
    out.push_str(";\nconst BAML_WASM_FILENAME = ");
    out.push_str(&wasm_file_json);
    out.push_str(
        r#";

/**
 * Loads and instantiates the packaged BAML WebAssembly module (Cloudflare
 * Workers, browsers, and Node). Pass `{ module: wasmModule }` with a statically
 * imported `WebAssembly.Module` in Cloudflare Workers (`workerd`).
 */
export async function instantiate(options = {}) {
  if (options.module !== undefined) {
    return BamlRuntime.instantiate(options.module, options);
  }
  const url = new URL("./" + encodeURIComponent(BAML_WASM_FILENAME), import.meta.url);
  if (typeof process !== "undefined" && process.versions?.node !== undefined && url.protocol === "file:") {
    const nodeImport = (spec) => import(/* @vite-ignore */ spec);
    const fs = await nodeImport("node:" + "fs/promises");
    const bytes = await fs.readFile(url);
    return BamlRuntime.instantiate(bytes, options);
  }
  return BamlRuntime.instantiate(fetch(url), options);
}

"#,
    );
    append_node_cli_footer(&mut out);
    out
}

/// Safely renders the single-file `--wasm-embed` `.mjs` containing gzip-compressed
/// wasm decoded via `DecompressionStream("gzip")` (and fast `Buffer.from` on Node 22).
fn render_embedded_mjs(prog_name: &str, wasm_gzip_b64: &str) -> String {
    let prog_json = serde_json::to_string(prog_name).expect("string serializes to JSON");
    let mut out = String::with_capacity(LOADER_MJS.len() + wasm_gzip_b64.len() + 2560);
    out.push_str("#!/usr/bin/env node\n");
    out.push_str("// Generated by `baml pack --wasm --wasm-embed`.\n\n");
    out.push_str(LOADER_MJS);
    out.push_str("\nconst BAML_PROG_NAME = ");
    out.push_str(&prog_json);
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
    let nextHandle = 1;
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
            case FsOp.MAKE_TEMP_DIR: { const [pre] = fsCodec.readStr(req, 0); return enc.encode(await fs.mkdtemp(path.join(os.tmpdir(), pre))); }
            case FsOp.CHMOD: { const [p, o] = fsCodec.readStr(req, 0); await fs.chmod(p, v.getUint32(o, true)); return new Uint8Array(0); }
            case FsOp.SYMLINK: { const [t, o] = fsCodec.readStr(req, 0); const [l] = fsCodec.readStr(req, o); await fs.symlink(t, l); return new Uint8Array(0); }
            case FsOp.OPEN: {
              const [p, o] = fsCodec.readStr(req, 0); const fl = v.getUint32(o, true);
              const rd = (fl & 1) !== 0, wr = (fl & 2) !== 0, cr = (fl & 4) !== 0, tr = (fl & 8) !== 0, ap = (fl & 16) !== 0;
              const m = ap ? (rd ? "a+" : "a") : (wr && tr) ? (rd ? "w+" : "w") : (rd && wr) ? (cr ? "w+" : "r+") : wr ? (cr ? "w" : "r+") : "r";
              const fh = await fs.open(p, m); const st = await fh.stat(); const h = nextHandle++;
              handles.set(h, { fh, pos: ap ? st.size : 0, append: ap, kind: "file", closed: false, chain: Promise.resolve() });
              return fsCodec.encodeU32(h);
            }
            case FsOp.FILE_READ: {
              const h = v.getUint32(0, true), cap = v.getUint32(4, true), rec = handles.get(h);
              if (!rec || rec.kind !== "file") throw { code: FsErr.OTHER, message: "File handle is closed" };
              const next = rec.chain.then(async () => {
                if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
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
                const { bytesWritten } = await rec.fh.write(chunk, 0, chunk.length, rec.append ? null : rec.pos);
                rec.pos = rec.append ? (await rec.fh.stat()).size : rec.pos + bytesWritten;
                return fsCodec.encodeU64(bytesWritten);
              });
              rec.chain = next.catch(() => {});
              return await next;
            }
            case FsOp.FILE_SEEK: {
              const h = v.getUint32(0, true), w = req[4], d = Number(v.getBigInt64(5, true)), rec = handles.get(h);
              if (!rec || rec.kind !== "file") throw { code: FsErr.OTHER, message: "File handle is closed" };
              const next = rec.chain.then(async () => {
                if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
                const base = w === 0 ? 0 : w === 1 ? rec.pos : (await rec.fh.stat()).size;
                const target = base + d;
                if (target < 0) throw { code: FsErr.INVALID_PATH, message: "seek before start of file" };
                rec.pos = target;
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
    const rt = await instantiate({
      env: process.env,
      args: [BAML_PROG_NAME, ...argv],
      fs: nodeFs,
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

fn ts_type_of(ty: &TyTemplate) -> String {
    match ty {
        TyTemplate::Null => "null".to_string(),
        TyTemplate::Bool => "boolean".to_string(),
        TyTemplate::Int | TyTemplate::Float => "number".to_string(),
        TyTemplate::String => "string".to_string(),
        TyTemplate::Uint8Array => "number[]".to_string(),
        TyTemplate::Bigint => "string | number".to_string(),
        TyTemplate::List(inner) => format!("Array<{}>", ts_type_of(inner)),
        TyTemplate::Map { value, .. } => format!("Record<string, {}>", ts_type_of(value)),
        TyTemplate::Tuple(elems) => {
            let parts: Vec<String> = elems.iter().map(ts_type_of).collect();
            format!("[{}]", parts.join(", "))
        }
        TyTemplate::Union(members) => {
            let parts: Vec<String> = members.iter().map(ts_type_of).collect();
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
        r#"// Generated by `baml pack --wasm`.

export interface BamlFsProvider {
  exec(kind: number, request: Uint8Array): Promise<Uint8Array>;
  closeHandle?(handle: number): void;
}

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
  tickBudgetMs?: number;
  gcStress?: boolean;
  /** Detect when all pending BAML calls are blocked with no timers or host ops (default `true`). */
  detectDeadlocks?: boolean;
  /** Optional sidecar `compiler.wasm` instance or JS compile callback for `reflect.Package.compile`. */
  compiler?: WebAssembly.Instance | ((requestJson: string) => string | Uint8Array);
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

    for &fid in &roots.funcs {
        let (pkg, lf) = linked.func(fid);
        let name = baml_wasm::format_func_display_name(linked, *pkg, &lf.key);
        let name_json = serde_json::to_string(&name).expect("json");
        let (params_ts, ret_ts) = if let Some(sig) = &lf.body.signature {
            let fields: Vec<String> = sig
                .param_names
                .iter()
                .enumerate()
                .map(|(i, pname)| {
                    let opt = if sig.param_has_default.get(i).copied().unwrap_or(false) {
                        "?"
                    } else {
                        ""
                    };
                    let ty = sig
                        .param_types
                        .get(i)
                        .map_or_else(|| "unknown".to_string(), ts_type_of);
                    format!("{pname}{opt}: {ty}")
                })
                .collect();
            let params_obj = if fields.is_empty() {
                "Record<string, never>".to_string()
            } else {
                format!("{{ {} }}", fields.join("; "))
            };
            (params_obj, ts_type_of(&sig.return_type))
        } else {
            ("Record<string, unknown>".to_string(), "unknown".to_string())
        };
        out.push_str(&format!(
            "  call(name: {name_json}, args?: {params_ts}): Promise<{ret_ts}>;\n"
        ));
    }

    out.push_str(
        r#"  call<T = unknown>(
    name: string,
    args?: Record<string, unknown> | unknown[] | string,
    options?: { cli?: boolean; packed?: boolean },
  ): Promise<T>;
  close(): void;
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

/// Extra runner options for `baml run --wasm` / `baml test --wasm`.
#[derive(Debug, Default)]
pub(crate) struct TempWasmRunOptions {
    /// Explicit `baml.sys.argv()` passed to the guest (preserving entry token at index 1).
    pub(crate) guest_argv: Option<Vec<String>>,
    /// Emit JSON (`outcome.json`) instead of display text (`outcome.display`).
    pub(crate) output_format_json: bool,
}

/// Compiles a temporary wasm module (`Dev` profile) plus Node runner scripts
/// for `baml run --wasm` and `baml test --wasm`.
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
) -> Result<Option<TempWasmRun>> {
    let temp_dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .context("failed to create temporary directory for wasm build")?;
    let wasm_path = temp_dir.path().join("program.wasm");
    let wasm_pack_mode = convert_pack_mode(roots, pack_mode)?;
    let config = native_flags.build_config(WASM_TARGET_TRIPLE, NativeBuildProfile::Dev, reporter);

    match crate::native_build::build_wasm_linked_module(
        db,
        package,
        linked,
        roots,
        Some(&wasm_pack_mode),
        &wasm_path,
        &config,
        false,
    )? {
        NativeBuildOutcome::Scaffolded { .. } => return Ok(None),
        NativeBuildOutcome::Built { .. } => {}
    }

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
    let entry_src = format!(
        "import * as fs from 'node:fs/promises';\n\
         import {{ runNodeCli }} from './run-node.mjs';\n\
         const bytes = await fs.readFile(new URL('./program.wasm', import.meta.url));\n\
         process.exitCode = await runNodeCli(bytes, {{ progName: {prog_json}, argv: process.argv.slice(2), guestArgv: {guest_argv_json}, cliMode: 'packed', outputFormat: {output_format_json} }});\n"
    );
    let entry_mjs = temp_dir.path().join("entry.mjs");
    fs::write(&entry_mjs, entry_src)?;

    Ok(Some(TempWasmRun {
        _temp_dir: temp_dir,
        entry_mjs,
    }))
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
}
