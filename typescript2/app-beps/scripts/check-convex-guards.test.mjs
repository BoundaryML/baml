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

const accepted = {
  "a guarded mutation": fn(GUARD),
  "a comment before the guard": fn(`// Server only.\n    ${GUARD}`),
  "a guarded mutation with a space before its parenthesis": fn(GUARD, "mutation ("),
};
const refused = {
  "no guard": fn(""),
  "a commented-out guard": fn(`// ${GUARD}`),
  "a guard in a block comment": fn(`/* ${GUARD} */`),
  "a guard after other work": fn(`await ctx.db.delete(args.id);\n    ${GUARD}`),
  "an unguarded public query that is not listed": fn("", "query("),
  "an unguarded action": fn("", "action("),
  "an unguarded HTTP action": "export const hook = httpAction(async (ctx, request) => {});",
  "a guard only in the next function": fn("") + fn(GUARD, "internalMutation(", "next"),
};
// Beside a guarded function, so that missing one is not caught as finding none.
const hidden = {
  "a space before the parenthesis": fn("", "mutation ("),
  "a newline before the parenthesis": fn("", "mutation\n  ("),
  "type arguments": fn("", "mutation<Args>("),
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
