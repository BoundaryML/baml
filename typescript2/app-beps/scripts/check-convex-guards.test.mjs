// What check-convex-guards.mjs must accept and refuse.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./check-convex-guards.mjs", import.meta.url));

function passes(source) {
  const directory = mkdtempSync(join(tmpdir(), "convex-guards-"));
  try {
    writeFileSync(join(directory, "sample.ts"), source);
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

const http = (refusal) => `
export const hook = httpAction(async (ctx, request) => {
  try {
    requireServerSecret(request.headers.get("X-Secret") ?? "");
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
