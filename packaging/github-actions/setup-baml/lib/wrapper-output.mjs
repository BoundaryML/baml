import crypto from "node:crypto";
import fs from "node:fs";
import process from "node:process";
import { pathToFileURL } from "node:url";

const exactVersionPattern = /^[0-9][0-9A-Za-z.+_-]{0,127}$/;
const selectorPattern = /^(?:canary|nightly|[0-9][0-9A-Za-z.+_-]{0,127})$/;
const rustVersionPattern = /^[0-9][0-9A-Za-z.+-]{0,63}$/;
const rustProfilePattern = /^(?:release|dev)$/;

export function validateRustProfile(value) {
  const profile = value.trim();
  if (!rustProfilePattern.test(profile)) {
    throw new Error("rust-profile must be 'release' or 'dev'");
  }
  return profile;
}

function hashFileOrDefault(filePath) {
  if (!filePath || typeof filePath !== "string") {
    return "unlocked";
  }
  try {
    const data = fs.readFileSync(filePath);
    return crypto.createHash("sha256").update(data).digest("hex").slice(0, 16);
  } catch {
    return "unlocked";
  }
}

function sanitizeOutputLine(value) {
  if (typeof value !== "string" || /[\r\n]/.test(value)) {
    throw new Error("baml __rust-info returned an invalid multiline value");
  }
  return value;
}

export function parseRustInfo(output) {
  const data = JSON.parse(output);
  if (typeof data !== "object" || data === null || typeof data.needs_rust !== "boolean") {
    throw new Error("baml __rust-info returned unexpected JSON");
  }
  const rustProfile = validateRustProfile(String(data.rust_profile ?? "release"));
  if (!data.needs_rust) {
    return {
      needsRust: false,
      rustVersion: "",
      rustProfile,
      targetDir: "",
      lockfileHash: "unlocked",
    };
  }
  const rustVersion = String(data.rust_version ?? "").trim();
  if (!rustVersionPattern.test(rustVersion)) {
    throw new Error("baml __rust-info returned an invalid rust_version");
  }
  const targetDir = sanitizeOutputLine(String(data.target_dir ?? ""));
  const lockfileHash = hashFileOrDefault(data.lockfile);
  return {
    needsRust: true,
    rustVersion,
    rustProfile,
    targetDir,
    lockfileHash,
  };
}

function validateExactVersion(value) {
  const version = value.trim();
  if (!exactVersionPattern.test(version)) {
    throw new Error("the BAML wrapper did not report a resolved concrete toolchain version");
  }
  return version;
}

export function validateSelector(value) {
  const selector = value.trim();
  if (!selectorPattern.test(selector)) {
    throw new Error("toolchain must be canary, nightly, or an exact version containing only letters, digits, '.', '+', '_', and '-'");
  }
  return selector;
}

export function resolveSelector(output) {
  const unresolved = output.match(/^active selector: \(unresolved\)$/m);
  if (unresolved) {
    throw new Error("the BAML wrapper could not resolve the project toolchain selector");
  }
  const active = output.match(/^active selector: ([^\s(]+)(?:\s|$)/m);
  const configuredDefault = output.match(/^default selector: ([^\s]+)$/m);
  const selector = active?.[1] ?? configuredDefault?.[1];
  if (!selector) {
    throw new Error("the BAML wrapper did not report an active or default selector");
  }
  return validateSelector(selector);
}

// Wrapper 0.3+ prints `baml wrapper X` and then passes --version through to the
// selected toolchain (`baml-cli X`); wrapper 0.2 printed `baml toolchain X (...)`.
export function resolveVersion(output) {
  const match =
    output.match(/^baml-cli ([^\s(]+)(?:\s|$)/m) ??
    output.match(/^baml toolchain (?:baml-cli )?([^\s(]+)(?:\s|$)/m);
  if (!match || match[1] === "not") {
    throw new Error("the BAML wrapper did not report a resolved concrete toolchain version");
  }
  return validateExactVersion(match[1]);
}

async function main() {
  const mode = process.argv[2];
  const chunks = [];
  for await (const chunk of process.stdin) {
    chunks.push(chunk);
  }
  const input = Buffer.concat(chunks).toString("utf8");
  switch (mode) {
    case "validate-selector":
      process.stdout.write(`${validateSelector(input)}\n`);
      break;
    case "validate-rust-profile":
      process.stdout.write(`${validateRustProfile(input)}\n`);
      break;
    case "selector":
      process.stdout.write(`${resolveSelector(input)}\n`);
      break;
    case "version":
      process.stdout.write(`${resolveVersion(input)}\n`);
      break;
    case "rust-info": {
      const info = parseRustInfo(input);
      process.stdout.write(
        [
          `needs-rust=${info.needsRust ? "true" : "false"}`,
          `rust-version=${info.rustVersion}`,
          `rust-profile=${info.rustProfile}`,
          `rust-target-dir=${info.targetDir}`,
          `rust-lockfile-hash=${info.lockfileHash}`,
        ].join("\n") + "\n",
      );
      break;
    }
    default:
      throw new Error(
        "usage: wrapper-output.mjs <validate-selector|validate-rust-profile|selector|version|rust-info>",
      );
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    process.stderr.write(`setup-baml: ${error.message}\n`);
    process.exitCode = 1;
  });
}
