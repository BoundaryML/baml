import { execFileSync } from 'node:child_process';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

const here = dirname(fileURLToPath(import.meta.url));

function commitOf(): string {
  const given = process.env.TYPE_QUIZ_COMMIT;
  if (given !== undefined && given !== '') {
    return given;
  }
  try {
    return execFileSync('git', ['rev-parse', 'HEAD'], {
      encoding: 'utf8',
    }).trim();
  } catch {
    return 'unknown';
  }
}

const bridge = resolve(
  here,
  '../../baml_language/sdks/typescript/bridge_typescript_web',
);

export default defineConfig({
  base: './',
  build: {
    chunkSizeWarningLimit: 8000,
    target: 'esnext',
  },
  define: {
    __TYPE_QUIZ_COMMIT__: JSON.stringify(commitOf()),
  },
  optimizeDeps: { esbuildOptions: { target: 'esnext' } },
  plugins: [react()],
  resolve: {
    alias: {
      '@quiz/fmt': resolve(here, 'wasm/baml_fmt_wasm.js'),
      '@quiz/sdk': resolve(here, 'src/baml_sdk/index.ts'),
    },
  },
  server: {
    fs: { allow: [here, resolve(here, '..'), bridge] },
  },
});
