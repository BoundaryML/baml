import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { playwright } from '@vitest/browser-playwright';
import { defineConfig } from 'vitest/config';

const projectRoot = dirname(fileURLToPath(import.meta.url));

export default defineConfig({
  define: {
    __DEV__: true,
  },
  optimizeDeps: {
    entries: ['src/**/*.browser.test.{ts,tsx}', 'vitest.setup.browser.ts'],
    include: ['@testing-library/jest-dom/vitest', '@testing-library/react'],
  },
  plugins: [react()],
  resolve: {
    alias: {
      '@b/bridge_wasm': resolve(
        projectRoot,
        '../pkg-playground/wasm/bridge_wasm.js',
      ),
      '@b/pkg-playground': resolve(projectRoot, '../pkg-playground/src'),
    },
  },
  test: {
    projects: [
      {
        extends: true,
        test: {
          browser: {
            enabled: false,
          },
          css: true,
          environment: 'jsdom',
          exclude: ['src/**/*.browser.test.{ts,tsx}'],
          globals: true,
          include: ['src/**/*.test.{ts,tsx}'],
          name: 'unit',
          setupFiles: ['./vitest.setup.ts'],
        },
      },
      {
        extends: true,
        test: {
          browser: {
            enabled: true,
            headless: true,
            instances: [{ browser: 'chromium' }],
            provider: playwright(),
          },
          globals: true,
          include: ['src/**/*.browser.test.{ts,tsx}'],
          name: 'browser',
          setupFiles: ['./vitest.setup.browser.ts'],
        },
      },
    ],
  },
});
