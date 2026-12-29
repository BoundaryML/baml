// Fails when a public Convex function can be called without the server secret.
//
// Anyone can call a public Convex function directly: the deployment's URL is in the site's
// JavaScript. So every public mutation and action must check the secret before anything else, and
// so must every public query except those listed here, whose results anyone may read.
//
// Usage: node scripts/check-convex-guards.mjs [convex directory]
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const PUBLIC_QUERIES = new Set([
  "analysisJobs:getByBep",
  "analysisJobs:getByVersion",
  "beps:getByNumber",
  "beps:getNextNumber",
  "beps:list",
  "comments:allByBepNewestFirst",
  "comments:byBep",
  "comments:byBepPage",
  "comments:countsByPage",
  "comments:getLinkedItems",
  "comments:getLinkedItemsBatch",
  "comments:getReplies",
  "decisions:byBep",
  "decisions:get",
  "export:getAllBepsForExport",
  "export:getFullBepForExport",
  "issues:byBep",
  "issues:get",
  "issues:unresolvedByBep",
  "presence:getViewers",
  "userStances:getByBep",
  "userStances:getByBepVersion",
  "userStances:getHistoricalStances",
  "userStances:getStanceSummary",
  "userStances:getUserStanceForVersion",
  // Its argument is the credential.
  "users:authenticateWithToken",
  "users:list",
]);

const GUARD = String.raw`(?:requireServerSecret|guard)\(args\.secret\);`;
const GUARDED = new RegExp(String.raw`\bhandler: async \(ctx, args\) => \{\s*(?://[^\n]*\n\s*)*${GUARD}`);
const HTTP_GUARDED =
  /^httpAction\s*\(async \(ctx, request\) => \{\s*try \{\s*requireServerSecret\(request\.headers/;

const directory = process.argv[2] ?? fileURLToPath(new URL("../convex", import.meta.url));
const problems = [];
let checked = 0;

const files = readdirSync(directory, { recursive: true })
  .map(String)
  .filter((file) => /\.[jt]sx?$/.test(file) && !file.startsWith("_generated"));

for (const file of files) {
  const source = readFileSync(join(directory, file), "utf8");
  const lineAt = (index) => source.slice(0, index).split("\n").length;
  const module = file.replace(/\.[jt]sx?$/, "");

  // Another name for a builder would hide its functions from the search below.
  const alias = source.match(/\b(?:query|mutation|action|httpAction) as \w+|\b(?:query|mutation|action|httpAction)Generic\b|= (?:query|mutation|action|httpAction);|import \* as \w+ from "[^"]*_generated\/server"/);
  if (alias) problems.push(`${file}:${lineAt(alias.index)} uses "${alias[0]}"; use the plain builder`);

  const calls = [...source.matchAll(/(?<![\w.])(query|mutation|action|httpAction)\s*(?:<[^()]*>\s*)?\(/g)];
  for (const [index, call] of calls.entries()) {
    checked++;
    const [, kind] = call;
    const body = source.slice(call.index, calls[index + 1]?.index);
    const name = source.slice(0, call.index).match(/export const (\w+) = $/)?.[1];
    const label = `${file}:${lineAt(call.index)} ${kind} ${name ?? "(not a plain export)"}`;

    if (kind === "httpAction") {
      if (!HTTP_GUARDED.test(body)) problems.push(`${label} does not check the server secret first`);
      continue;
    }
    // Only this function: an unguarded one must not pass on a later internal function's guard.
    const own = body.split(/\nexport /)[0];
    if (GUARDED.test(own)) continue;
    if (kind === "query" && PUBLIC_QUERIES.has(`${module}:${name}`)) continue;
    problems.push(`${label} does not check the server secret first`);
  }
}

if (checked === 0) problems.push(`No public Convex functions found in ${directory}`);
if (problems.length > 0) {
  console.error("Public Convex functions anyone can call:\n" + problems.map((each) => `  ${each}`).join("\n"));
  console.error(
    "\nStart the handler with requireServerSecret(args.secret), or make the function internal."
  );
  process.exit(1);
}
console.log(`All ${checked} public Convex functions are guarded or listed as readable by anyone.`);
