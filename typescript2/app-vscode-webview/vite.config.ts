import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const projectRoot = dirname(fileURLToPath(import.meta.url));

const wasmNoCachePlugin = () => ({
  name: 'wasm-no-cache',
  configureServer(server: any) {
    server.middlewares.use((req: any, res: any, next: any) => {
      if (req.url?.includes('.wasm') || req.url?.includes('bridge_wasm') || req.url?.includes('@b/bridge_wasm')) {
        res.setHeader('Cache-Control', 'no-store, no-cache, must-revalidate');
        res.setHeader('Pragma', 'no-cache');
        res.setHeader('Expires', '0');
      }
      next();
    });
  },
});

const stableEntryCssPlugin = () => ({
  name: 'stable-entry-css',
  enforce: 'post' as const,
  generateBundle(_options: any, bundle: Record<string, any>) {
    const STABLE = 'assets/index.css';
    const entry = Object.values(bundle).find(
      (c) => c.type === 'chunk' && c.isEntry,
    );
    const importedCss: Set<string> | undefined = entry?.viteMetadata?.importedCss;
    if (!entry || !importedCss || importedCss.size === 0) return;

    const [oldName] = [...importedCss];
    if (oldName === STABLE) return;
    const asset = bundle[oldName];
    if (!asset) return;

    delete bundle[oldName];
    asset.fileName = STABLE;
    bundle[STABLE] = asset;
    importedCss.delete(oldName);
    importedCss.add(STABLE);

    for (const chunk of Object.values(bundle)) {
      if (chunk.type === 'asset' && chunk.fileName.endsWith('.html')) {
        const src =
          typeof chunk.source === 'string'
            ? chunk.source
            : Buffer.from(chunk.source).toString('utf8');
        chunk.source = src.split(oldName).join(STABLE);
      }
    }
  },
});

export default defineConfig({
  plugins: [react(), tailwindcss(), wasmNoCachePlugin(), stableEntryCssPlugin()],
  resolve: {
    dedupe: ['react', 'react-dom', 'monaco-editor', 'vscode', '@codingame/monaco-vscode-api'],
    alias: {
      react: resolve(projectRoot, 'node_modules/react'),
      'react-dom': resolve(projectRoot, 'node_modules/react-dom'),
      '@b/pkg-editor': resolve(projectRoot, '../pkg-editor/src'),
      '@b/pkg-playground': resolve(projectRoot, '../pkg-playground/src'),
      '@b/pkg-proto': resolve(projectRoot, '../pkg-proto/src'),
      '@b/bridge_wasm': resolve(projectRoot, '../pkg-playground/wasm/bridge_wasm.js'),
    }
  },
  worker: {
    format: 'es',
  },
  optimizeDeps: {
    exclude: ['@b/bridge_wasm', '@codingame/monaco-vscode-api', 'vscode', 'monaco-editor'],
    esbuildOptions: {
      target: 'esnext',
    },
  },
  server: {
    port: 4000,
    strictPort: true,
    cors: true,
    headers: {
      'Access-Control-Allow-Origin': '*',
    },
    watch: {
      ignored: ['!**/pkg-playground/wasm/**'],
    },
  },
  build: {
    target: 'esnext',
    rollupOptions: {
      output: {
        entryFileNames: 'assets/index.js',
        chunkFileNames: 'assets/[name]-[hash].js',
        assetFileNames: 'assets/[name]-[hash][extname]',
      }
    }
  },
  define: {
    __DEV__: process.env.NODE_ENV !== 'production'
  }
});
