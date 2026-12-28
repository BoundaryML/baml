import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  parseRustInfo,
  resolveSelector,
  resolveVersion,
  validateRustProfile,
  validateSelector,
} from "../lib/wrapper-output.mjs";

test("accepts supported channels and exact versions", () => {
  for (const selector of ["canary", "nightly", "0.16.0", "0.15.1-nightly.20260810.b", "1.0.0+build_7"]) {
    assert.equal(validateSelector(selector), selector);
  }
});

test("rejects paths, shell syntax, whitespace, and empty selectors", () => {
  for (const selector of ["", "../baml-cli", "1.2.3; echo bad", "1.2.3\nother", "v1.2.3"]) {
    assert.throws(() => validateSelector(selector));
  }
});

test("uses the wrapper default when there is no project override", () => {
  assert.equal(resolveSelector("default selector: canary\ninstalled toolchains: (none)\n"), "canary");
  assert.equal(resolveSelector("default selector: nightly\ninstalled toolchains: (none)\n"), "nightly");
});

test("reads the project selector selected by the wrapper", () => {
  const output = "default selector: canary\nactive selector: nightly (from /work/baml.toml)\ninstalled toolchains: (none)\n";
  assert.equal(resolveSelector(output), "nightly");
});

test("rejects unresolved and unsafe wrapper selectors", () => {
  assert.throws(() => resolveSelector("active selector: (unresolved)\nfailed to parse baml.toml\n"));
  assert.throws(() => resolveSelector("active selector: ../../baml-cli (from baml.toml)\n"));
  assert.throws(() => resolveSelector("installed toolchains: (none)\n"));
});

test("reads the toolchain version that wrapper 0.3+ passes through", () => {
  assert.equal(resolveVersion("baml wrapper 0.3.1\nbaml-cli 0.25.1\n"), "0.25.1");
  assert.equal(resolveVersion("baml wrapper 0.3.1\r\nbaml-cli 0.25.1\r\n"), "0.25.1");
  assert.equal(resolveVersion("baml wrapper 0.3.1\nbaml-cli 0.23.1-nightly.20261026.a\n"), "0.23.1-nightly.20261026.a");
});

test("rejects wrapper 0.3+ output without a toolchain version", () => {
  assert.throws(() => resolveVersion("baml wrapper 0.3.1\n"));
  assert.throws(() => resolveVersion("baml wrapper 0.3.1\nbaml-cli\n"));
  assert.throws(() => resolveVersion("baml wrapper 0.3.1\nbaml-cli nightly\n"));
});

test("reads concrete versions from wrapper 0.2 version output", () => {
  assert.equal(resolveVersion("baml wrapper 0.2.4\nbaml toolchain 0.16.0 (nightly)\n"), "0.16.0");
  assert.equal(resolveVersion("baml wrapper 0.2.5\nbaml toolchain 0.25.0\n"), "0.25.0");
  assert.equal(resolveVersion("baml wrapper 0.2.5\nbaml toolchain baml-cli 0.25.0 (local: /work/baml-cli)\n"), "0.25.0");
  assert.equal(resolveVersion("baml wrapper 0.2.4\nbaml toolchain 0.15.1-nightly.20260810.b (nightly, from /work/baml.toml)\n"), "0.15.1-nightly.20260810.b");
});

test("rejects unresolved version output", () => {
  assert.throws(() => resolveVersion("baml wrapper 0.2.4\nbaml toolchain not installed\n"));
  assert.throws(() => resolveVersion("baml wrapper 0.2.4\nbaml toolchain canary\n"));
  assert.throws(() => resolveVersion("baml wrapper 0.2.4\nbaml toolchain nightly\n"));
});

test("validates rust-profile values", () => {
  assert.equal(validateRustProfile("release"), "release");
  assert.equal(validateRustProfile("dev"), "dev");
  assert.throws(() => validateRustProfile("debug"));
  assert.throws(() => validateRustProfile("release\nfoo=bar"));
});

test("parses baml __rust-info output for pure and Rust-backed projects", () => {
  const pure = parseRustInfo(
    JSON.stringify({
      needs_rust: false,
      rust_version: "1.100.1",
      rust_profile: "release",
      home: "/work",
      lockfile: null,
      target_dir: "/work/.baml/rust/target",
    }),
  );
  assert.deepEqual(pure, {
    needsRust: false,
    rustVersion: "",
    rustProfile: "release",
    targetDir: "",
    lockfileHash: "unlocked",
  });

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "setup-baml-test-"));
  try {
    const lockfile = path.join(tmp, "Cargo.lock");
    fs.writeFileSync(lockfile, "version = 4\n");
    const withRust = parseRustInfo(
      JSON.stringify({
        needs_rust: true,
        rust_version: "1.100.1",
        rust_profile: "dev",
        home: tmp,
        lockfile,
        target_dir: path.join(tmp, ".baml/rust/target"),
      }),
    );
    assert.equal(withRust.needsRust, true);
    assert.equal(withRust.rustVersion, "1.100.1");
    assert.equal(withRust.rustProfile, "dev");
    assert.equal(withRust.targetDir, path.join(tmp, ".baml/rust/target"));
    assert.match(withRust.lockfileHash, /^[0-9a-f]{16}$/);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("rejects malformed or unsafe __rust-info output", () => {
  assert.throws(() => parseRustInfo("not json"));
  assert.throws(() =>
    parseRustInfo(
      JSON.stringify({
        needs_rust: true,
        rust_version: "1.100.1; rm -rf /",
        rust_profile: "release",
        target_dir: "/work/.baml/rust/target",
      }),
    ),
  );
  assert.throws(() =>
    parseRustInfo(
      JSON.stringify({
        needs_rust: true,
        rust_version: "1.100.1",
        rust_profile: "release",
        target_dir: "/work\nevil=1",
      }),
    ),
  );
});
