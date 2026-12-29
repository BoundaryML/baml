// Fails when a public Convex function can be called without the server secret.
//
// Anyone can call a public Convex function directly: the deployment's URL is in the site's
// JavaScript. So every public mutation and action must check the secret before anything else, and
// so must every public query except those listed here, whose results anyone may read.
//
// It reads the code's syntax tree and refuses whatever it does not recognise: a public function
// must be written as `export const name = mutation({ ..., handler: async (ctx, args) => {...} })`.
//
// Usage: node scripts/check-convex-guards.mjs [convex directory]
import { readdirSync, readFileSync } from "node:fs";
import { join, posix } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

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

const BUILDERS = new Set(["query", "mutation", "action", "httpAction"]);
const GUARD = "requireServerSecret";
/** What may be imported from convex/server, which also has builders for public functions. */
const CONVEX_SERVER = new Set(["httpRouter", "defineSchema", "defineTable"]);

/** The one module loaded with a dynamic import: it exists only once it has been generated. */
const BAML_CLIENT = '"../baml_sdk"';

/** The packages these files may import from. Another could export builders of its own. */
const PACKAGES = new Set(["convex/server", "convex/values", "@anthropic-ai/sdk"]);

/** What Convex generates. Nothing else in `_generated` is read here, so nothing else may be used. */
const GENERATED = ["_generated/api", "_generated/dataModel", "_generated/server"];

const EXTENSION = /\.[cm]?[jt]sx?$/;

const directory = process.argv[2] ?? fileURLToPath(new URL("../convex", import.meta.url));
const problems = [];
let checked = 0;

/** Whether `statement` is `requireServerSecret(...)`, with an argument `accepts` allows. */
function isGuard(statement, accepts) {
  if (!statement || !ts.isExpressionStatement(statement)) return false;
  const call = statement.expression;
  return (
    ts.isCallExpression(call) &&
    !call.questionDotToken &&
    ts.isIdentifier(call.expression) &&
    call.expression.text === GUARD &&
    call.arguments.length === 1 &&
    accepts(call.arguments[0])
  );
}

/** The names of a function's two parameters, or null when they are written any other way. */
function parameters(node) {
  if (!node || !(ts.isArrowFunction(node) || ts.isFunctionExpression(node))) return null;
  if (node.asteriskToken || !ts.isBlock(node.body) || node.parameters.length !== 2) return null;
  const plain = node.parameters.every(
    (each) => ts.isIdentifier(each.name) && !each.initializer && !each.dotDotDotToken
  );
  return plain ? node.parameters.map((each) => each.name.text) : null;
}

/** `mutation({ ..., handler: async (ctx, args) => { requireServerSecret(args.secret); ... } })` */
function functionIsGuarded(call) {
  const [config] = call.arguments;
  if (call.arguments.length !== 1 || !ts.isObjectLiteralExpression(config)) return false;
  // A spread or a computed name could replace the handler.
  const plain = config.properties.every(
    (each) => ts.isPropertyAssignment(each) && ts.isIdentifier(each.name)
  );
  const handlers = config.properties.filter((each) => each.name?.text === "handler");
  if (!plain || handlers.length !== 1) return false;
  const handler = handlers[0].initializer;
  const names = parameters(handler);
  if (!names) return false;
  return isGuard(
    handler.body.statements[0],
    (given) =>
      ts.isPropertyAccessExpression(given) &&
      ts.isIdentifier(given.expression) &&
      given.expression.text === names[1] &&
      given.name.text === "secret"
  );
}

/** An HTTP action that starts by checking the secret in a `try` whose `catch` answers and stops. */
function httpActionIsGuarded(call) {
  const [handler] = call.arguments;
  const names = parameters(handler);
  if (call.arguments.length !== 1 || !names) return false;
  const first = handler.body.statements[0];
  if (!first || !ts.isTryStatement(first) || !first.catchClause || first.finallyBlock) return false;
  // Exactly `request.headers.get("...") ?? ""`: any other fallback could supply the secret itself.
  const header = /^(\w+)\.headers\.get\("[\w-]+"\) \?\? ""$/;
  const fromRequest = (given) => header.exec(given.getText())?.[1] === names[1];
  if (first.tryBlock.statements.length !== 1) return false;
  if (!isGuard(first.tryBlock.statements[0], fromRequest)) return false;
  const refusal = first.catchClause.block.statements;
  return (
    refusal.length === 1 &&
    (ts.isReturnStatement(refusal[0]) || ts.isThrowStatement(refusal[0])) &&
    !mentions(refusal[0], names[0])
  );
}

function mentions(node, name) {
  if (ts.isIdentifier(node) && node.text === name) return true;
  return ts.forEachChild(node, (child) => mentions(child, name)) ?? false;
}

/** Whether an identifier only names a property (`ctx.db.query`, `{ query: 1 }`), not a value. */
function isPropertyName(node) {
  const { parent } = node;
  return (
    (ts.isPropertyAccessExpression(parent) && parent.name === node) ||
    ((ts.isPropertyAssignment(parent) ||
      ts.isPropertySignature(parent) ||
      ts.isMethodDeclaration(parent)) &&
      parent.name === node)
  );
}

function checkFile(file) {
  const path = join(directory, file);
  const source = ts.createSourceFile(path, readFileSync(path, "utf8"), ts.ScriptTarget.Latest, true);
  const module = file.replace(EXTENSION, "");
  const report = (node, message) => {
    const { line } = source.getLineAndCharacterOfPosition(node.getStart());
    problems.push(`${file}:${line + 1} ${message}`);
  };

  // The build refuses these files too, but what they contain cannot be judged here.
  for (const each of source.parseDiagnostics) {
    const { line } = source.getLineAndCharacterOfPosition(each.start);
    const message = ts.flattenDiagnosticMessageText(each.messageText, " ");
    problems.push(`${file}:${line + 1} does not parse: ${message}`);
  }

  /** The module that `from` names, such as "lib/prompts", or null when this scan does not read it. */
  function localModule(from) {
    // An extension could pick a different file of the same name.
    if (!from.startsWith(".") || EXTENSION.test(from)) return null;
    const resolved = posix.join(posix.dirname(file), from);
    return modules.includes(resolved) || GENERATED.includes(resolved) ? resolved : null;
  }

  function checkImport(node) {
    const from = node.moduleSpecifier.text;
    const clause = node.importClause;
    if (!clause || clause.isTypeOnly) return;
    // A module this scan does not read could export a builder under another name.
    const module = localModule(from);
    if (module === null && !PACKAGES.has(from)) {
      return report(node, `imports "${from}", which this check does not read`);
    }
    if (clause.name?.text === GUARD || clause.namedBindings?.name?.text === GUARD) {
      report(node, `"${GUARD}" is not from ./serverSecret`);
    }
    const generated = module === "_generated/server";
    const server = from === "convex/server";
    if (!generated && !server) return;
    const named = clause.namedBindings;
    if (clause.name || !named || !ts.isNamedImports(named)) {
      return report(node, `imports all of "${from}"; import the names it uses`);
    }
    for (const each of named.elements) {
      if (each.isTypeOnly) continue;
      if (each.propertyName) report(each, `renames "${each.propertyName.text}"; use its own name`);
      else if (server && !CONVEX_SERVER.has(each.name.text)) {
        report(each, `imports "${each.name.text}" from convex/server; use ./_generated/server`);
      }
    }
  }

  function checkBuilder(node) {
    const kind = node.text;
    const call = node.parent;
    if (!ts.isCallExpression(call) || call.expression !== node) {
      return report(node, `uses "${kind}" other than by calling it`);
    }
    checked++;
    if (kind === "httpAction") {
      if (!httpActionIsGuarded(call)) {
        report(node, "httpAction does not check the server secret first");
      }
      return;
    }
    const variable = call.parent;
    const statement = variable.parent?.parent;
    const exported =
      ts.isVariableDeclaration(variable) &&
      variable.initializer === call &&
      ts.isIdentifier(variable.name) &&
      ts.isVariableStatement(statement) &&
      statement.modifiers?.some((each) => each.kind === ts.SyntaxKind.ExportKeyword);
    if (!exported) return report(node, `${kind} is not a plain "export const"`);
    const name = variable.name.text;
    if (functionIsGuarded(call)) return;
    if (kind === "query" && PUBLIC_QUERIES.has(`${module}:${name}`)) return;
    report(node, `${kind} ${name} does not check the server secret first`);
  }

  function visit(node) {
    if (ts.isImportDeclaration(node)) {
      checkImport(node);
      // The names it imports are not uses of them, but the guard must be the real one.
      const named = node.importClause?.namedBindings;
      if (named && ts.isNamedImports(named)) {
        for (const each of named.elements) {
          const real = localModule(node.moduleSpecifier.text) === "serverSecret" && !each.propertyName;
          if (each.name.text === GUARD && !real) report(each, `"${GUARD}" is not from ./serverSecret`);
        }
      }
      return;
    }
    const loads =
      ts.isImportEqualsDeclaration(node) ||
      (ts.isExportDeclaration(node) && node.moduleSpecifier && !node.isTypeOnly) ||
      (ts.isCallExpression(node) &&
        node.expression.kind === ts.SyntaxKind.ImportKeyword &&
        node.arguments[0]?.getText() !== BAML_CLIENT) ||
      (ts.isIdentifier(node) && node.text === "require" && !isPropertyName(node));
    if (loads) report(node, "loads a module other than with a plain import");
    if (ts.isIdentifier(node) && !isPropertyName(node)) {
      if (BUILDERS.has(node.text)) checkBuilder(node);
      const isCall = ts.isCallExpression(node.parent) && node.parent.expression === node;
      if (node.text === GUARD && !isCall && module !== "serverSecret") {
        report(node, `uses "${GUARD}" other than by calling it`);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
}

const files = readdirSync(directory, { recursive: true })
  .map((file) => String(file).replaceAll("\\", "/"))
  .filter((file) => EXTENSION.test(file) && !file.startsWith("_generated/"));
const modules = files.map((file) => file.replace(EXTENSION, ""));
for (const file of files) checkFile(file);

for (const each of new Set(modules.filter((name, index) => modules.indexOf(name) !== index))) {
  problems.push(`${each} is the name of more than one file`);
}

if (checked === 0) problems.push(`No public Convex functions found in ${directory}`);
if (problems.length > 0) {
  console.error("Public Convex functions anyone can call:\n" + problems.map((each) => `  ${each}`).join("\n"));
  console.error(
    `\nStart the handler with ${GUARD}(args.secret), or make the function internal.`
  );
  process.exit(1);
}
console.log(`All ${checked} public Convex functions are guarded or listed as readable by anyone.`);
