import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';

export default defineConfig({
  base: './',
  build: { emptyOutDir: true, outDir: 'dist' },
  plugins: [tailwindcss()],
});
