// Node 22+ host filesystem provider and CLI runner shared by `baml run --wasm`,
// `baml test --wasm`, and packed `.mjs` executables.
//
// Wires `baml_host.fs_op` / `fs_close_handle` directly to `node:fs/promises`
// (real OS files, permissions, symlinks, streaming handles, atomic renames —
// zero in-wasm VFS and zero `BAML_WASM_MOUNT` / `syncBack`).

import * as fs from "node:fs/promises";
import { constants as fsConstants } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as crypto from "node:crypto";
import { BamlRuntime, FsErr, FsKind, FsOp, fsCodec } from "./loader.mjs";

const encoder = new TextEncoder();

function mapErrno(err) {
  switch (err?.code) {
    case "ENOENT":
      return FsErr.NOT_FOUND;
    case "EACCES":
    case "EPERM":
      return FsErr.PERMISSION_DENIED;
    case "EEXIST":
      return FsErr.ALREADY_EXISTS;
    case "EISDIR":
      return FsErr.IS_A_DIRECTORY;
    case "ENOTDIR":
      return FsErr.NOT_A_DIRECTORY;
    case "EINVAL":
      return FsErr.INVALID_PATH;
    default:
      return FsErr.OTHER;
  }
}

/** Creates a Node `fs` provider implementing all 21 `fs_proto` opcodes over `node:fs/promises`. */
export function createNodeFs() {
  const handles = new Map();
  const appendQueues = new Map();
  let nextHandle = 1;

  function serializeAppend(inodeKey, fn) {
    const prev = appendQueues.get(inodeKey) ?? Promise.resolve();
    const next = prev.then(fn);
    const tail = next.catch(() => {});
    appendQueues.set(inodeKey, tail);
    tail.finally(() => {
      if (appendQueues.get(inodeKey) === tail) appendQueues.delete(inodeKey);
    });
    return next;
  }

  return {
    async exec(kind, req) {
      const v = new DataView(req.buffer, req.byteOffset, req.byteLength);
      try {
        switch (kind) {
          case FsOp.CWD:
            return encoder.encode(process.cwd());
          case FsOp.EXISTS: {
            const [p] = fsCodec.readStr(req, 0);
            try {
              await fs.access(p);
              return new Uint8Array([1]);
            } catch {
              return new Uint8Array([0]);
            }
          }
          case FsOp.READ_FILE: {
            const [p] = fsCodec.readStr(req, 0);
            const buf = await fs.readFile(p);
            return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
          }
          case FsOp.WRITE_FILE: {
            const [p, o1] = fsCodec.readStr(req, 0);
            const [data] = fsCodec.readBytes(req, o1);
            await fs.writeFile(p, data);
            return new Uint8Array(0);
          }
          case FsOp.WRITE_ATOMIC: {
            const [p, o1] = fsCodec.readStr(req, 0);
            const [data] = fsCodec.readBytes(req, o1);
            const dir = path.dirname(p);
            const tmp = path.join(
              dir,
              `.baml-tmp-${process.pid}-${crypto.randomBytes(6).toString("hex")}`,
            );
            try {
              await fs.writeFile(tmp, data);
              await fs.rename(tmp, p);
            } catch (e) {
              await fs.unlink(tmp).catch(() => {});
              throw e;
            }
            return new Uint8Array(0);
          }
          case FsOp.STAT: {
            const [p, o1] = fsCodec.readStr(req, 0);
            const follow = req[o1] !== 0;
            const st = follow ? await fs.stat(p) : await fs.lstat(p);
            const k = st.isFile()
              ? FsKind.FILE
              : st.isDirectory()
                ? FsKind.DIR
                : st.isSymbolicLink()
                  ? FsKind.SYMLINK
                  : FsKind.OTHER;
            const isExec = (st.mode & 0o111) !== 0;
            return fsCodec.encodeStat(k, st.size, isExec, st.mtimeMs);
          }
          case FsOp.READ_DIR: {
            const [p] = fsCodec.readStr(req, 0);
            const dirents = await fs.readdir(p, { withFileTypes: true });
            const entries = dirents.map((d) => ({
              name: d.name,
              kind: d.isFile()
                ? FsKind.FILE
                : d.isDirectory()
                  ? FsKind.DIR
                  : d.isSymbolicLink()
                    ? FsKind.SYMLINK
                    : FsKind.OTHER,
            }));
            entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
            return fsCodec.encodeReadDir(entries);
          }
          case FsOp.MKDIR: {
            const [p, o1] = fsCodec.readStr(req, 0);
            const recursive = req[o1] !== 0;
            await fs.mkdir(p, { recursive });
            return new Uint8Array(0);
          }
          case FsOp.REMOVE: {
            const [p, o1] = fsCodec.readStr(req, 0);
            const mode = req[o1] ?? 0;
            if (mode === 0) await fs.unlink(p);
            else if (mode === 1) await fs.rmdir(p);
            else {
              const st = await fs.lstat(p);
              if (!st.isDirectory()) {
                throw { code: FsErr.OTHER, message: `${p}: not a directory` };
              }
              await fs.rm(p, { recursive: true, force: false });
            }
            return new Uint8Array(0);
          }
          case FsOp.RENAME: {
            const [src, o1] = fsCodec.readStr(req, 0);
            const [dst] = fsCodec.readStr(req, o1);
            await fs.rename(src, dst);
            return new Uint8Array(0);
          }
          case FsOp.COPY: {
            const [src, o1] = fsCodec.readStr(req, 0);
            const [dst] = fsCodec.readStr(req, o1);
            await fs.copyFile(src, dst);
            return new Uint8Array(0);
          }
          case FsOp.CANONICALIZE: {
            const [p] = fsCodec.readStr(req, 0);
            const real = await fs.realpath(p);
            return encoder.encode(real);
          }
          case FsOp.MAKE_TEMP_DIR: {
            const [prefix] = fsCodec.readStr(req, 0);
            const tmpBase = os.tmpdir();
            const base = tmpBase.endsWith(path.sep) ? tmpBase : tmpBase + path.sep;
            const created = await fs.mkdtemp(base + prefix);
            return encoder.encode(created);
          }
          case FsOp.CHMOD: {
            const [p, o1] = fsCodec.readStr(req, 0);
            const mode = v.getUint32(o1, true);
            await fs.chmod(p, mode);
            return new Uint8Array(0);
          }
          case FsOp.SYMLINK: {
            const [target, o1] = fsCodec.readStr(req, 0);
            const [linkPath] = fsCodec.readStr(req, o1);
            await fs.symlink(target, linkPath);
            return new Uint8Array(0);
          }
          case FsOp.OPEN: {
            const [p, o1] = fsCodec.readStr(req, 0);
            const flags = v.getUint32(o1, true);
            const rd = (flags & 1) !== 0;
            const wr = (flags & 2) !== 0;
            const cr = (flags & 4) !== 0;
            const tr = (flags & 8) !== 0;
            const ap = (flags & 16) !== 0;
            const createNew = (flags & 32) !== 0;
            let fh;
            if (createNew) {
              const modeFlags =
                (rd ? fsConstants.O_RDWR : fsConstants.O_WRONLY) |
                fsConstants.O_CREAT |
                fsConstants.O_EXCL |
                (ap ? fsConstants.O_APPEND : 0) |
                (fsConstants.O_NOFOLLOW ?? 0);
              fh = await fs.open(p, modeFlags, 0o666);
            } else {
              let modeStr;
              if (ap) modeStr = rd ? "a+" : "a";
              else if (wr && tr) modeStr = rd ? "w+" : "w";
              else if (rd && wr) modeStr = cr ? "w+" : "r+";
              else if (wr) modeStr = cr ? "w" : "r+";
              else modeStr = "r";
              fh = await fs.open(p, modeStr);
            }
            const h = nextHandle++;
            let inodeKey = null;
            if (ap) {
              let st;
              try {
                st = await fh.stat();
              } catch (e) {
                await fh.close().catch(() => {});
                throw e;
              }
              if (st.isFile()) inodeKey = `${st.dev}:${st.ino}`;
            }
            handles.set(h, {
              fh,
              pos: 0,
              append: ap,
              inodeKey,
              kind: "file",
              closed: false,
              chain: Promise.resolve(),
            });
            return fsCodec.encodeU32(h);
          }
          case FsOp.FILE_READ: {
            const h = v.getUint32(0, true);
            const cap = v.getUint32(4, true);
            const rec = handles.get(h);
            if (!rec || rec.kind !== "file") {
              throw { code: FsErr.OTHER, message: "File handle is closed" };
            }
            const next = rec.chain.then(async () => {
              if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
              if (rec.pos === null) {
                throw { code: FsErr.OTHER, message: "file cursor position is unknown after append" };
              }
              if (cap === 0) {
                const st = await rec.fh.stat();
                const rem = Math.max(0, st.size - rec.pos);
                if (rem === 0) return new Uint8Array(0);
                const buf = Buffer.allocUnsafe(rem);
                const { bytesRead } = await rec.fh.read(buf, 0, rem, rec.pos);
                rec.pos += bytesRead;
                return new Uint8Array(buf.buffer, buf.byteOffset, bytesRead);
              }
              const buf = Buffer.allocUnsafe(cap);
              const { bytesRead } = await rec.fh.read(buf, 0, cap, rec.pos);
              rec.pos += bytesRead;
              return new Uint8Array(buf.buffer, buf.byteOffset, bytesRead);
            });
            rec.chain = next.catch(() => {});
            return await next;
          }
          case FsOp.FILE_WRITE: {
            const h = v.getUint32(0, true);
            const [chunk] = fsCodec.readBytes(req, 4);
            const rec = handles.get(h);
            if (!rec || rec.kind !== "file") {
              throw { code: FsErr.OTHER, message: "File handle is closed" };
            }
            const next = rec.chain.then(async () => {
              if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
              let bytesWritten;
              if (rec.append) {
                if (rec.inodeKey !== null) {
                  bytesWritten = await serializeAppend(rec.inodeKey, async () => {
                    const { bytesWritten: bw } = await rec.fh.write(chunk, 0, chunk.length, null);
                    try {
                      rec.pos = (await rec.fh.stat()).size;
                    } catch {
                      rec.pos = null;
                    }
                    return bw;
                  });
                } else {
                  ({ bytesWritten } = await rec.fh.write(chunk, 0, chunk.length, null));
                  try {
                    const st = await rec.fh.stat();
                    rec.pos = st.isCharacterDevice() ? st.size : null;
                  } catch {
                    rec.pos = null;
                  }
                }
              } else {
                if (rec.pos === null) {
                  throw { code: FsErr.OTHER, message: "file cursor position is unknown" };
                }
                ({ bytesWritten } = await rec.fh.write(chunk, 0, chunk.length, rec.pos));
                rec.pos += bytesWritten;
              }
              return fsCodec.encodeU64(bytesWritten);
            });
            rec.chain = next.catch(() => {});
            return await next;
          }
          case FsOp.FILE_SEEK: {
            const h = v.getUint32(0, true);
            const whence = req[4];
            const delta = v.getBigInt64(5, true);
            const rec = handles.get(h);
            if (!rec || rec.kind !== "file") {
              throw { code: FsErr.OTHER, message: "File handle is closed" };
            }
            const next = rec.chain.then(async () => {
              if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
              let base = 0n;
              if (whence === 1) {
                if (rec.pos === null) {
                  throw { code: FsErr.OTHER, message: "file cursor position is unknown after append" };
                }
                base = BigInt(rec.pos);
              } else if (whence === 2) {
                base = BigInt((await rec.fh.stat()).size);
              }
              const target = base + delta;
              if (target < 0n) {
                throw { code: FsErr.INVALID_PATH, message: "seek before start of file" };
              }
              if (target > BigInt(Number.MAX_SAFE_INTEGER)) {
                throw {
                  code: FsErr.OTHER,
                  message: "seek offset exceeds exact JavaScript integer range",
                };
              }
              rec.pos = Number(target);
              return fsCodec.encodeU64(target);
            });
            rec.chain = next.catch(() => {});
            return await next;
          }
          case FsOp.FILE_FLUSH: {
            const h = v.getUint32(0, true);
            const rec = handles.get(h);
            if (!rec || rec.kind !== "file") {
              throw { code: FsErr.OTHER, message: "File handle is closed" };
            }
            const next = rec.chain.then(async () => {
              if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
              await rec.fh.sync();
              return new Uint8Array(0);
            });
            rec.chain = next.catch(() => {});
            return await next;
          }
          case FsOp.FILE_TRUNCATE: {
            const h = v.getUint32(0, true);
            const len = v.getBigUint64(4, true);
            const rec = handles.get(h);
            if (!rec || rec.kind !== "file") {
              throw { code: FsErr.OTHER, message: "File handle is closed" };
            }
            if (len > BigInt(Number.MAX_SAFE_INTEGER)) {
              throw { code: FsErr.OTHER, message: "length exceeds exact JavaScript integer range" };
            }
            const next = rec.chain.then(async () => {
              if (rec.closed) throw { code: FsErr.OTHER, message: "File handle is closed" };
              await rec.fh.truncate(Number(len));
              return new Uint8Array(0);
            });
            rec.chain = next.catch(() => {});
            return await next;
          }
          case FsOp.FILE_CLOSE: {
            const h = v.getUint32(0, true);
            const rec = handles.get(h);
            if (!rec || rec.kind !== "file") {
              return new Uint8Array(0);
            }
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
          case FsOp.LOCK:
            throw {
              code: FsErr.UNSUPPORTED,
              message: "baml.fs.lock requires OS advisory file locks, which Node's node:fs does not expose",
            };
          default:
            throw { code: FsErr.UNSUPPORTED, message: `unsupported fs op ${kind}` };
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
}

/**
 * Runs a BAML wasm binary from Node as a CLI command (used by `baml run --wasm`,
 * `baml test --wasm`, and packed `.mjs` entrypoints).
 */
export async function runNodeCli(
  wasmBytes,
  {
    progName,
    argv,
    guestArgv,
    callName,
    cliMode = "packed",
    outputFormat = "text",
    compiler,
    supportsRuntimeCompile = true,
    defaultCompilerPath,
  },
) {
  const compilerPath = supportsRuntimeCompile
    ? process.env.BAML_WASM_COMPILER || defaultCompilerPath
    : undefined;
  const rawCompiler =
    compiler ?? (compilerPath ? await fs.readFile(compilerPath) : undefined);
  const rt = await BamlRuntime.instantiate(wasmBytes, {
    env: process.env,
    args: guestArgv ?? [progName, ...argv],
    fs: createNodeFs(),
    compiler: rawCompiler,
    gcStress: process.env.BAML_GC_STRESS === "1",
    maxHeapBytes: process.env.BAML_WASM_MAX_HEAP
      ? Number(process.env.BAML_WASM_MAX_HEAP)
      : undefined,
  });
  try {
    const outcome = await rt.callRaw(
      callName ?? progName,
      argv,
      cliMode === "packed" ? { packed: true } : { cli: true },
    );
    if (outcome.status === "returned") {
      if (outputFormat === "json") {
        if (outcome.json !== null && outcome.json !== undefined) {
          process.stdout.write(outcome.json);
          if (!outcome.json.endsWith("\n")) process.stdout.write("\n");
        }
      } else if (outcome.display !== null && outcome.display !== undefined) {
        process.stdout.write(outcome.display);
        if (!outcome.display.endsWith("\n")) process.stdout.write("\n");
      }
      return 0;
    }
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
    return outcome.exit_code ?? 1;
  } finally {
    rt.close();
  }
}
