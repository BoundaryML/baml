import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import url from "node:url";

const FORMAT_VERSION = 2;

const ECMA_CONTAINERS = new Set([
  "String", "Number", "BigInt", "Boolean", "Symbol",
  "Array", "ReadonlyArray", "Map", "Set", "WeakMap", "WeakSet",
  "ArrayBuffer", "SharedArrayBuffer", "DataView",
  "Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array",
  "Int32Array", "Uint32Array", "Float32Array", "Float64Array",
  "BigInt64Array", "BigUint64Array",
  "Iterator", "IteratorObject", "AsyncIterator", "Generator", "AsyncGenerator",
  "Error", "TypeError", "RangeError", "SyntaxError", "EvalError",
  "ReferenceError", "URIError", "AggregateError",
  "Object", "Function", "Promise", "Date", "RegExp",
  "JSON", "Math", "Reflect", "Atomics",
  "WeakRef", "FinalizationRegistry", "Proxy",
]);

const ECMA_FUNCTIONS = new Set([
  "parseInt", "parseFloat", "isNaN", "isFinite",
  "encodeURI", "encodeURIComponent", "decodeURI", "decodeURIComponent",
]);

const WEB_CONTAINERS = new Set([
  "Console", "Performance",
  "Request", "Response", "Headers", "FormData", "WebSocket",
  "URL", "URLSearchParams",
  "Blob", "File", "TextEncoder", "TextDecoder",
  "TextEncoderStream", "TextDecoderStream",
  "ReadableStream", "WritableStream", "TransformStream",
  "ReadableStreamDefaultReader", "WritableStreamDefaultWriter",
  "CompressionStream", "DecompressionStream",
  "EventTarget", "Event", "CustomEvent", "AbortController", "AbortSignal",
  "MessageChannel", "MessagePort", "BroadcastChannel",
  "Crypto", "SubtleCrypto", "DOMException",
]);

const WEB_FUNCTIONS = new Set([
  "fetch", "structuredClone", "atob", "btoa",
  "setTimeout", "setInterval", "clearTimeout", "clearInterval",
  "queueMicrotask", "reportError",
]);

const CONSTRUCTOR_SUFFIX = "Constructor";

const SINGLETONS = new Map([
  ["JSON", "JSON"],
  ["Math", "Math"],
  ["Reflect", "Reflect"],
  ["Atomics", "Atomics"],
  ["Console", "console"],
  ["Performance", "performance"],
]);

const NODE_MODULES = new Set([
  "assert", "buffer", "child_process", "crypto", "dns", "events", "fs",
  "fs/promises", "http", "https", "net", "os", "path", "process",
  "querystring", "readline", "stream", "timers", "tls", "url", "util",
  "worker_threads", "zlib",
]);

const NODE_FILES = [
  "assert.d.ts", "buffer.d.ts", "child_process.d.ts", "crypto.d.ts",
  "dns.d.ts", "events.d.ts", "fs.d.ts", "fs/promises.d.ts", "http.d.ts",
  "https.d.ts", "net.d.ts", "os.d.ts", "path.d.ts", "process.d.ts",
  "querystring.d.ts", "readline.d.ts", "stream.d.ts", "timers.d.ts",
  "tls.d.ts", "url.d.ts", "util.d.ts", "worker_threads.d.ts", "zlib.d.ts",
];

const NODE_MODULE_INTERFACES = new Map([
  ["path", new Set(["PlatformPath"])],
  ["process", new Set(["Process"])],
  ["util", new Set(["TextDecoder", "TextEncoder"])],
]);

const NODE_CONTAINER_INTERFACES = new Map([
  ["buffer", new Set(["Buffer", "Blob", "File"])],
  ["fs", new Set(["Stats", "Dirent", "Dir"])],
  ["fs/promises", new Set(["FileHandle"])],
  ["http", new Set(["Agent", "Server", "IncomingMessage", "ServerResponse"])],
  ["net", new Set(["Socket", "Server"])],
  ["stream", new Set(["Readable", "Writable", "Duplex", "Transform"])],
  ["tls", new Set(["TLSSocket", "Server"])],
  ["url", new Set(["URL", "URLSearchParams"])],
]);

const args = process.argv.slice(2);
const rootFlag = args.indexOf("--repo-root");
if (rootFlag >= 0 && args[rootFlag + 1] === undefined) {
  console.error("ts-surface: --repo-root needs a path");
  process.exit(2);
}
const repoRoot = path.resolve(rootFlag >= 0 ? args[rootFlag + 1] : ".");

const require = createRequire(url.pathToFileURL(path.join(repoRoot, "package.json")));
const ts = require("typescript");
const tsPackage = require("typescript/package.json");
const tsLibDir = path.dirname(require.resolve("typescript/lib/typescript.js"));

let nodeTypesVersion = null;
let nodeTypesDir = null;
try {
  nodeTypesDir = path.dirname(require.resolve("@types/node/package.json"));
  nodeTypesVersion = require("@types/node/package.json").version;
} catch {
}

const modules = new Map();

function moduleFor(name, kind) {
  let m = modules.get(name);
  if (!m) {
    m = { name, kind, containers: new Map(), functions: new Map() };
    modules.set(name, m);
  }
  return m;
}

function containerFor(module, name, kind, since) {
  let c = module.containers.get(name);
  if (!c) {
    c = { name, kind, sources: new Set(), members: new Map(), doc: null, since };
    module.containers.set(name, c);
  }
  c.sources.add(since);
  if (kind !== "interface") c.kind = kind;
  return c;
}

function jsdocDescription(node, sourceFile) {
  const ranges = ts.getLeadingCommentRanges(sourceFile.text, node.pos) ?? [];
  for (const range of ranges.reverse()) {
    const text = sourceFile.text.slice(range.pos, range.end);
    if (!text.startsWith("/**")) continue;
    const lines = [];
    for (const raw of text.split("\n")) {
      const line = raw
        .replace(/^\s*\/?\*+\/?\s?/, "")
        .replace(/\s*\*\/\s*$/, "")
        .trimEnd();
      if (line.trimStart().startsWith("@")) break;
      lines.push(line);
    }
    const description = lines.join("\n").trim();
    if (description) return description;
  }
  return null;
}

function signatureText(member, sourceFile) {
  return member
    .getText(sourceFile)
    .replace(/\/\*\*[\s\S]*?\*\//g, "")
    .replace(/\s+/g, " ")
    .replace(/;$/, "")
    .trim();
}

function declarationHead(node, sourceFile) {
  const text = signatureText(node, sourceFile);
  const brace = text.indexOf("{");
  return (brace < 0 ? text : text.slice(0, brace)).trim();
}

function memberName(member, sourceFile) {
  const name = member.name;
  if (!name) {
    if (ts.isCallSignatureDeclaration(member)) return "(call)";
    if (ts.isConstructSignatureDeclaration(member)) return "(new)";
    if (ts.isIndexSignatureDeclaration(member)) return "(index)";
    return null;
  }
  if (ts.isIdentifier(name) || ts.isStringLiteral(name)) return name.text;
  return sourceFile.text.slice(name.getStart(sourceFile), name.end).replace(/\s+/g, " ").trim();
}

function addMember(container, member, sourceFile, { since, isStatic }) {
  const name = memberName(member, sourceFile);
  if (name === null) return;
  const sig = signatureText(member, sourceFile);
  const key = `${isStatic ? "static " : ""}${name}`;
  let entry = container.members.get(key);
  if (!entry) {
    entry = {
      name,
      static: isStatic,
      signatures: [],
      doc: null,
      since,
      optional: Boolean(member.questionToken),
    };
    container.members.set(key, entry);
  }
  if (!entry.signatures.includes(sig)) entry.signatures.push(sig);
  entry.doc ??= jsdocDescription(member, sourceFile);
}

function addFunction(module, node, sourceFile, since) {
  const name = node.name?.text;
  if (!name) return;
  const sig = signatureText(node, sourceFile);
  let entry = module.functions.get(name);
  if (!entry) {
    entry = { name, signatures: [], doc: null, since };
    module.functions.set(name, entry);
  }
  if (!entry.signatures.includes(sig)) entry.signatures.push(sig);
  entry.doc ??= jsdocDescription(node, sourceFile);
}

function addPooledMember(module, member, sourceFile) {
  const name = memberName(member, sourceFile);
  if (name === null) return;
  const sig = signatureText(member, sourceFile);
  let entry = module.functions.get(name);
  if (!entry) {
    entry = { name, signatures: [], doc: null, since: "node" };
    module.functions.set(name, entry);
  }
  if (!entry.signatures.includes(sig)) entry.signatures.push(sig);
  entry.doc ??= jsdocDescription(member, sourceFile);
}

function sinceOf(fileName) {
  const m = /lib\.(es\d+|es5|esnext|dom)/.exec(path.basename(fileName));
  return m ? m[1] : path.basename(fileName).replace(/^lib\.|\.d\.ts$/g, "");
}

function walkLibFile(filePath, isDom) {
  const text = fs.readFileSync(filePath, "utf8");
  const sourceFile = ts.createSourceFile(filePath, text, ts.ScriptTarget.Latest, false);
  const since = sinceOf(filePath);
  const allowContainers = isDom ? WEB_CONTAINERS : ECMA_CONTAINERS;
  const allowFunctions = isDom ? WEB_FUNCTIONS : ECMA_FUNCTIONS;
  const moduleName = isDom ? "(web)" : "(globals)";
  const module = moduleFor(moduleName, isDom ? "web" : "globals");

  for (const stmt of sourceFile.statements) {
    if (ts.isInterfaceDeclaration(stmt)) {
      const declared = stmt.name.text;
      const base = declared.endsWith(CONSTRUCTOR_SUFFIX)
        ? declared.slice(0, -CONSTRUCTOR_SUFFIX.length)
        : declared;
      if (!allowContainers.has(declared) && !allowContainers.has(base)) continue;
      const isStatic = declared.endsWith(CONSTRUCTOR_SUFFIX) && allowContainers.has(base);
      const name = SINGLETONS.get(base) ?? base;
      const container = containerFor(module, name, isStatic ? "class" : "interface", since);
      container.doc ??= jsdocDescription(stmt, sourceFile);
      for (const member of stmt.members) {
        addMember(container, member, sourceFile, { since, isStatic });
      }
    } else if (ts.isFunctionDeclaration(stmt) && stmt.name) {
      if (!allowFunctions.has(stmt.name.text)) continue;
      addFunction(module, stmt, sourceFile, since);
    } else if (ts.isVariableStatement(stmt)) {
      for (const decl of stmt.declarationList.declarations) {
        if (!ts.isIdentifier(decl.name) || !decl.type) continue;
        const valueName = decl.name.text;
        if (ts.isTypeReferenceNode(decl.type) && ts.isIdentifier(decl.type.typeName)) {
          const typeName = decl.type.typeName.text;
          if (SINGLETONS.get(typeName) !== valueName) continue;
          if (!allowContainers.has(typeName)) continue;
          containerFor(module, valueName, "namespace", since);
        } else if (ts.isTypeLiteralNode(decl.type)) {
          if (!allowContainers.has(valueName)) continue;
          if (SINGLETONS.has(valueName)) continue;
          const container = containerFor(module, valueName, "class", since);
          for (const member of decl.type.members) {
            addMember(container, member, sourceFile, { since, isStatic: true });
          }
        }
      }
    } else if (
      ts.isModuleDeclaration(stmt) &&
      ts.isIdentifier(stmt.name) &&
      stmt.body &&
      ts.isModuleBlock(stmt.body)
    ) {
      const name = stmt.name.text;
      if (!allowContainers.has(name)) continue;
      const container = containerFor(module, SINGLETONS.get(name) ?? name, "namespace", since);
      container.doc ??= jsdocDescription(stmt, sourceFile);
      for (const declared of stmt.body.statements) {
        if (ts.isFunctionDeclaration(declared) && declared.name) {
          addMember(container, declared, sourceFile, { since, isStatic: true });
        }
      }
    }
  }
}

function walkNodeModuleFile(filePath) {
  const text = fs.readFileSync(filePath, "utf8");
  const sourceFile = ts.createSourceFile(filePath, text, ts.ScriptTarget.Latest, false);

  function visitModuleBody(bareName, body, nested = false) {
    const module = moduleFor(`node:${bareName}`, "node");
    const containerInterfaces = NODE_CONTAINER_INTERFACES.get(bareName);
    const pooledInterfaces = NODE_MODULE_INTERFACES.get(bareName);
    for (const stmt of body.statements ?? []) {
      if (ts.isFunctionDeclaration(stmt) && stmt.name) {
        if (!nested) addFunction(module, stmt, sourceFile, "node");
      } else if (ts.isVariableStatement(stmt)) {
        if (!nested) {
          for (const decl of stmt.declarationList.declarations) {
            if (ts.isIdentifier(decl.name)) {
              addPooledMember(module, decl, sourceFile);
            }
          }
        }
      } else if (ts.isClassDeclaration(stmt) && stmt.name) {
        const container = containerFor(module, stmt.name.text, "class", "node");
        container.doc ??= jsdocDescription(stmt, sourceFile);
        for (const member of stmt.members) {
          addMember(container, member, sourceFile, {
            since: "node",
            isStatic: (ts.getCombinedModifierFlags(member) & ts.ModifierFlags.Static) !== 0,
          });
        }
      } else if (ts.isInterfaceDeclaration(stmt)) {
        const name = stmt.name.text;
        if (pooledInterfaces?.has(name)) {
          for (const member of stmt.members) {
            addPooledMember(module, member, sourceFile);
          }
        } else if (containerInterfaces?.has(name)) {
          const container = containerFor(module, name, "interface", "node");
          container.doc ??= jsdocDescription(stmt, sourceFile);
          for (const member of stmt.members) {
            addMember(container, member, sourceFile, { since: "node", isStatic: false });
          }
        }
      } else if (ts.isModuleDeclaration(stmt) && stmt.body && ts.isModuleBlock(stmt.body)) {
        visitModuleBody(bareName, stmt.body, true);
      }
    }
  }

  for (const stmt of sourceFile.statements) {
    if (
      ts.isModuleDeclaration(stmt) &&
      ts.isStringLiteral(stmt.name) &&
      stmt.body &&
      ts.isModuleBlock(stmt.body)
    ) {
      const bare = stmt.name.text.replace(/^node:/, "");
      if (NODE_MODULES.has(bare)) visitModuleBody(bare, stmt.body);
    }
  }
}

function standardRank(file) {
  if (file.startsWith("lib.es5.")) return 5;
  const year = /^lib\.es(\d{4})\./.exec(file);
  if (year) return Number(year[1]);
  if (file.startsWith("lib.esnext")) return 9998;
  return 9999;
}

const libFiles = fs
  .readdirSync(tsLibDir)
  .sort((a, b) => standardRank(a) - standardRank(b) || (a < b ? -1 : a > b ? 1 : 0));
for (const file of libFiles) {
  if (!file.startsWith("lib.") || !file.endsWith(".d.ts")) continue;
  walkLibFile(path.join(tsLibDir, file), file.startsWith("lib.dom"));
}

const missingNodeFiles = [];
if (nodeTypesDir) {
  for (const rel of NODE_FILES) {
    const p = path.join(nodeTypesDir, rel);
    if (fs.existsSync(p)) walkNodeModuleFile(p);
    else missingNodeFiles.push(rel);
  }
  if (missingNodeFiles.length === NODE_FILES.length) {
    console.error(`ts-surface: none of the expected @types/node files exist under ${nodeTypesDir}`);
    process.exit(2);
  }
}

const byName = (a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);

const doc = {
  format_version: FORMAT_VERSION,
  typescript_version: tsPackage.version,
  types_node_version: nodeTypesVersion,
  scope: {
    globals: [...ECMA_CONTAINERS].sort(),
    global_functions: [...ECMA_FUNCTIONS].sort(),
    web: [...WEB_CONTAINERS].sort(),
    web_functions: [...WEB_FUNCTIONS].sort(),
    node_modules: [...NODE_MODULES].sort(),
    node_files_missing: missingNodeFiles.sort(),
  },
  modules: [...modules.values()]
    .map((m) => ({
      name: m.name,
      kind: m.kind,
      containers: [...m.containers.values()]
        .map((c) => ({
          name: c.name,
          kind: c.kind,
          singleton: c.kind === "namespace",
          doc: c.doc,
          since: c.since,
          sources: [...c.sources].sort(),
          members: [...c.members.values()]
            .map((member) => ({ ...member, signatures: [...member.signatures].sort() }))
            .sort((a, b) => byName(a, b) || Number(a.static) - Number(b.static)),
        }))
        .sort(byName),
      functions: [...m.functions.values()]
        .map((f) => ({ ...f, signatures: [...f.signatures].sort() }))
        .sort(byName),
    }))
    .sort(byName),
};

process.stdout.write(JSON.stringify(doc, null, 2) + "\n");
