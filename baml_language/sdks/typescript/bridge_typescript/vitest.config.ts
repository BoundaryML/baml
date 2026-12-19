import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

export default defineConfig({
  resolve: {
    alias: [
      {
        find: /^\.\/native\.js$/,
        replacement: fileURLToPath(new URL("./dist/native.js", import.meta.url)),
      },
    ],
  },
  test: {
    environment: "node",
    globals: true,
  },
});
