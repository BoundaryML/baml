// What check-convex-guards.mjs must accept and refuse.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./check-convex-guards.mjs", import.meta.url));

function passes(source, others = {}) {
  const directory = mkdtempSync(join(tmpdir(), "convex-guards-"));
  try {
    writeFileSync(join(directory, "sample.ts"), source);
    writeFileSync(join(directory, "serverSecret.ts"), "export function requireServerSecret() {}");
    for (const [name, text] of Object.entries(others)) writeFileSync(join(directory, name), text);
    return spawnSync(process.execPath, [script, directory]).status === 0;
  } finally {
    rmSync(directory, { recursive: true });
  }
}

const GUARD = "requireServerSecret(args.secret);";
const fn = (first, builder = "mutation(", name = "write") => `
export const ${name} = ${builder}{
  args: { secret: v.string() },
  handler: async (ctx, args) => {
    ${first}
    await ctx.db.delete(args.id);
  },
});
`;

const HEADER = 'request.headers.get("X-Secret") ?? ""';
const http = (refusal, given = HEADER) => `
export const hook = httpAction(async (ctx, request) => {
  try {
    requireServerSecret(${given});
  } catch {
    ${refusal}
  }
  await ctx.runMutation(internal.beps.write);
});
`;

const accepted = {
  "a guarded mutation": fn(GUARD),
  "a comment before the guard": fn(`// Server only.\n    ${GUARD}`),
  "a guarded mutation with a space before its parenthesis": fn(GUARD, "mutation ("),
  "a guarded HTTP action": http("return new Response(null, { status: 401 });"),
  "imports from the directory and known packages": `
import { v } from "convex/values";
import { mutation } from "./_generated/server";
import { requireServerSecret } from "./serverSecret";
${fn(GUARD)}`,
  "a dynamic import of the BAML client": `${fn(GUARD)}const baml = await import("../baml_sdk");`,
  "other uses of the word query": fn(GUARD) + 'const rows = ctx.db.query("beps");',
};
const refused = {
  "no guard": fn(""),
  "a commented-out guard": fn(`// ${GUARD}`),
  "a guard in a block comment": fn(`/* ${GUARD} */`),
  "a guard after other work": fn(`await ctx.db.delete(args.id);\n    ${GUARD}`),
  "an unguarded public query that is not listed": fn("", "query("),
  "an unguarded action": fn("", "action("),
  "an unguarded HTTP action": "export const hook = httpAction(async (ctx, request) => {});",
  "an HTTP action that goes on after a refusal": http("// Continue."),
  "an HTTP action that writes in its refusal": http("return ctx.runMutation(internal.beps.write);"),
  "an HTTP action that supplies the secret itself": http(
    "return new Response(null, { status: 401 });",
    'request.headers.get("X-Secret") ?? process.env.BCS_CONVEX_SECRET!'
  ),
  "a guard that is a default import": `import requireServerSecret from "./fake";\n${fn(GUARD)}`,
  "a guard that is a named import from elsewhere": `import { requireServerSecret } from "./fake";\n${fn(GUARD)}`,
  "a guard from another module named serverSecret": `import { requireServerSecret } from "../support/serverSecret";\n${fn(GUARD)}`,
  "a guard from a nested module named serverSecret": `import { requireServerSecret } from "./lib/serverSecret";\n${fn(GUARD)}`,
  "a guard from a file with another extension": `import { requireServerSecret } from "./serverSecret.mjs";\n${fn(GUARD)}`,
  "a file that does not parse": `${fn(GUARD)}const broken = ;`,
  "a guarded handler in a comment": fn("").replace(
    "  handler",
    `  /* handler: async (ctx, args) => {\n    ${GUARD}\n  }, */\n  handler`
  ),
  "a guarded handler in a string": fn("").replace("  handler", `  note: "handler: ${GUARD}",\n  handler`),
  "a handler a spread can replace": fn(GUARD).replace("\n});", "\n  ...other,\n});"),
  "a guard that is only defined locally": `function requireServerSecret() {}\n${fn(GUARD)}`,
  "a guard on something other than the secret": fn("requireServerSecret(SECRET);"),
  "a guard that may not run": fn(`if (args.check) ${GUARD}`),
  "a guard only in the next function": fn("") + fn(GUARD, "internalMutation(", "next"),
};
// Beside a guarded function, so that missing one is not caught as finding none.
const hidden = {
  "a space before the parenthesis": fn("", "mutation ("),
  "a newline before the parenthesis": fn("", "mutation\n  ("),
  "type arguments": fn("", "mutation<Args>("),
  "a comment before the parenthesis": fn("", "mutation /* write */ ("),
  "parentheses around the builder": fn("", "(mutation)("),
  "a renamed builder without spaces": "const write=mutation;",
  "a namespace import in single quotes": "import * as server from './_generated/server';",
  "a dynamic import": 'const server = await import("./_generated/server");',
  "a roundabout path": 'import { mutation as write } from "./_generated/./server.js";',
  "a builder from outside the directory": 'import { mutation as write } from "../support/builders";',
  "a builder from an unknown generated module": 'import { build } from "./_generated/helper";',
  "a builder from a module that is not there": 'import { build } from "./missing";',
  "a builder from an unknown package": 'import { write } from "builders";',
  "an import-equals": 'import server = require("./_generated/server");',
  "a dynamic import of a computed path": "const server = await import(path);",
  "a re-export": 'export { mutation as write } from "./_generated/server";',
  "a generic builder": 'import { mutationGeneric } from "convex/server";',
  "a renamed import": 'import { mutation as write } from "./_generated/server";',
  "a renamed builder": "const write = mutation;",
  "a namespace import": 'import * as server from "./_generated/server";',
};

for (const [name, source] of Object.entries(accepted)) {
  test(`accepts ${name}`, () => assert.equal(passes(source), true));
}
for (const [name, source] of Object.entries(refused)) {
  test(`refuses ${name}`, () => assert.equal(passes(source), false));
}
for (const [name, source] of Object.entries(hidden)) {
  test(`refuses an unguarded function behind ${name}`, () =>
    assert.equal(passes(fn(GUARD, "mutation(", "ok") + source), false));
}
test("refuses two files with one module name", () => {
  assert.equal(passes(fn(GUARD), { "other.js": "export {};" }), true);
  assert.equal(passes(fn(GUARD), { "serverSecret.js": "export {};" }), false);
});
