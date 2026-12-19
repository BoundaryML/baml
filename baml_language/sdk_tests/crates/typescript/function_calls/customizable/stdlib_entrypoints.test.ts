import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import { argv_sync, argv } from "./baml_sdk/baml/sys/index.js";
import { exists_sync, exists } from "./baml_sdk/baml/fs/index.js";
import { isTestRuntime } from "./test_runtime.js";

let existsSync: typeof import("node:fs").existsSync;
let readFileSync: typeof import("node:fs").readFileSync;
let join: typeof import("node:path").join;
if (isTestRuntime("node")) {
  ({ existsSync, readFileSync } = await import("node:fs"));
  ({ join } = await import("node:path"));
}

function generatedSdkFile(relPath: string): string | null {
  const path = join(process.cwd(), "baml_sdk", relPath);
  if (!existsSync(path)) return null;
  return readFileSync(path, "utf8");
}

describe("function_calls — portable stdlib entry points", () => {
  it("stdlib_entrypoints_native_baml_sys_argv_is_callable_as_an_entry_point", async () => {
    expect(Array.isArray(argv_sync())).toBe(true);
    expect(Array.isArray(await argv())).toBe(true);
  });
});

describe.runIf(isTestRuntime("node"))(
  "function_calls — Node filesystem stdlib entry points",
  () => {
    it("stdlib_entrypoints_sysop_fs_exists_callable_as_entry_point", async () => {
      expect(exists_sync(".")).toBe(true);
      expect(await exists(".")).toBe(true);
    });
  },
);

describe.runIf(isTestRuntime("node"))(
  "function_calls — compiler intrinsic source surface",
  () => {
    it("stdlib_entrypoints_compiler_intrinsics_are_not_emitted_as_entry_points", () => {
      const forbidden: Array<[string, string]> = [
        ["vendor/log/index.ts", '"log.info"'],
        ["vendor/log/index.ts", '"log.debug"'],
        ["vendor/log/index.ts", '"log.warn"'],
        ["vendor/log/index.ts", '"log.error"'],
        ["baml/events/index.ts", '"baml.events.send"'],
      ];

      for (const [relPath, snippet] of forbidden) {
        const contents = generatedSdkFile(relPath);
        if (contents !== null) expect(contents).not.toContain(snippet);
      }
    });
  },
);
