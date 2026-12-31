import { defineConfig } from 'tsup';

export default defineConfig((options) => ({
  bundle: true,
  clean: !options.watch,
  entry: ['src/extension.ts'],
  external: ['vscode'],
  format: ['cjs'],
  noExternal: [/^(?!vscode$)/],
  outDir: 'dist',
  outExtension: () => ({ js: '.js' }),
  platform: 'node',
  sourcemap: true,
  splitting: false,
  target: 'node18',
  treeshake: true,
}));
